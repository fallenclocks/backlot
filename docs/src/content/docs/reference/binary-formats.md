---
title: "Binary Formats (`.bclip`, `.bsdf`, `.bmesh`)"
description: "Wire-level binary layout for .bclip v1 keyframes, .bsdf v1 signed-distance grids, and .bmesh v1 skinned custom body meshes."
---

This engineering reference defines the exact little-endian binary wire layouts shared between `tools/blender/` Python exporters and Backlot's Rust runtime (`crates/backlot-stage`). All three formats verify integrity with an **FNV-1a-64** trailer checksum (`offset_basis = 0xcbf29ce484222325`, `prime = 0x00000100000001b3`).

---

## 1. Binary `.bclip` Keyframe Format (`BCLP` v1)

Exported by `tools/blender/backlot_export.py` into `clips/<node_id>_<role>.bclip`.

1. **Header (`32` bytes):**
   * `[0..4]` `magic`: `b"BCLP"`
   * `[4..6]` `version`: `u16 = 1`
   * `[6..8]` `flags`: `u16`:
     - `bit 0` (`1 << 0`): `LOOPING`
     - `bit 1` (`1 << 1`): `HAS_ROOT_MOTION`
     - `bit 2` (`1 << 2`): `ADDITIVE`
     - `bit 3` (`1 << 3`): `TPOSE_REFERENCE` — rotations are normalized to Backlot's Canonical T-Pose Reference (`L arm = +X`, `R arm = -X`, `legs = -Z`) for bijective retargeting.
   * `[8..10]` `fps`: `u16` (`1..=240`, typically `30`)
   * `[10..12]` `bone_count`: `u16` (`0..=256`)
   * `[12..16]` `frame_count`: `u32` (`1..=18000`)
   * `[16..18]` `marker_count`: `u16` (`0..=512`)
   * `[18..20]` `reserved` (`source_pelvis_height_mm`): `u16` — authored pelvis rest height in millimeters (`300..=2000`; `0` = legacy `1.0x` fallback). Runtime scales `SKEL_Pelvis` local translations proportionally by `(target_pelvis_height_mm / source_pelvis_height_mm).clamp(0.65, 1.45)`.
   * `[20..24]` `duration_ms`: `u32`
   * `[24..32]` `clip_id_hash`: `u64` (FNV-1a-64 hash of clip name)
2. **Bone Track Descriptors (`bone_count * 4` bytes):**
   * `bone_id: u16` (canonical `rage9_biped_v1` IDs for all 62 extended bones; deterministic folded FNV-1a `u16` IDs for extra keyed bones)
   * `track_flags: u16` (`bit 0` = `has_translation`, `bit 1` = `has_rotation`). Core humanoid spine/limb/finger chains emit rotations only (`track_flags = 2`); `SKEL_ROOT`, `SKEL_Pelvis`, facial, and `AUX_*` bones preserve translations.
3. **Bone Track Samples (in descriptor order):**
   * If `has_translation`: `frame_count * [i16; 3]` (`tx, ty, tz` quantized in `0.5 mm` units: `round(meters * 2000.0).clamp(-32767, 32767)`).
   * If `has_rotation`: `frame_count * [i16; 4]` (`qx, qy, qz, qw` quantized via `round(component * 32767.0).clamp(-32767, 32767)`).
4. **Root Motion Table (`frame_count * [i16; 4]`, present only when `flags & 2 != 0`):**
   * `dx_half_mm, dy_half_mm, dz_half_mm, dyaw_centideg`.
5. **Marker Table (`marker_count` entries):**
   * `time_ms: u32`, `kind: u16` (`0`=event, `1`=audio_cue, `2`=hit, `3`=parry, `4`=prop_attach), `name_len: u16` (`<= 128`), followed by `name_len` UTF-8 bytes.
6. **Trailer (`8` bytes):** `checksum_fnv1a64: u64` computed over bytes `0..(len - 8)`.

---

## 2. Binary `.bsdf` Local SDF Format (v1, `4,136` Bytes)

Custom body-mesh and prop-collision proxies bake signed distances in parent-bone local space (`z_up_rh`) to `sdfs/<proxy>.bsdf`:

- **Header (`32` bytes):** magic `"BSDF"`, `version = 1`, `flags`, `dims = [16, 16, 16]`, `parent_bone_id`, `voxel_size_mm`, `origin_local: [f32; 3]`.
- **Payload (`4,096` bytes):** `16 x 16 x 16` quantized `i8` signed-distance voxels.
- **Trailer (`8` bytes):** FNV-1a-64 checksum over bytes `0..4128`.

---

## 3. Binary `.bmesh` v1 Skinned Body Mesh Format

Shared bit-identically between `tools/blender/backlot_body_kit.py` and `crates/backlot-stage/src/body_mesh.rs`:

| Section | Count / Size | Layout |
| :--- | :--- | :--- |
| **Header** | `24 B` | `magic: [u8; 4] = "BMES"`, `version: u16 = 1`, `flags: u16 = 0`, `vertex_count: u32`, `index_count: u32`, `bone_count: u16`, `morph_count: u16`, `material_count: u16`, `reserved: u16 = 0` |
| **Bone Palette** | `bone_count * 68 B` | `canonical_bone_id: u16`, `pad: u16 = 0`, `inv_bind_mat4: [f32; 16]` (column-major) |
| **Rest Vertices** | `vertex_count * 64 B` | `pos: [f32; 3]`, `normal: [f32; 3]`, `uv: [f32; 2]`, `bone_ids: [u16; 4]` (palette indices), `bone_weights: [f32; 4]`, `region_mask: u32` (`DEFORM_REGION_*`), `material_id: u8`, `pad: [u8; 3]` |
| **Indices** | `index_count * 4 B` | `u32` triangle index list (`index_count % 3 == 0`) |
| **Morph Targets** | `morph_count` blocks | `name_len: u16`, `delta_count: u32`, UTF-8 `name`, followed by `delta_count * 28 B`: `(vert_idx: u32, dpos: [f32; 3], dnorm: [f32; 3])` |
| **Trailer** | `8 B` | `u64` FNV-1a-64 over all preceding bytes |

### Runtime Vertex Buffer Parity (`SkinnedMeshVertex`)

`skin_and_morph_bmesh()` in `crates/backlot-stage/src/body_mesh.rs` evaluates sparse morph deltas in **rest space** first, normalizes, and applies 4-bone Linear Blend Skinning (`bone_world_mat * inv_bind_mat4`), outputting 32-byte `#[repr(C)]` `SkinnedMeshVertex` records (`pos: [f32; 3]`, `region_mask: u32`, `normal: [f32; 3]`, `material_id: u32`) matching `DeformVertexPod` in `shaders/backlot_tier2_deform.hlsl` byte-for-byte.

### Canonical Bone ID Resolution

- Canonical `rage9_biped_v1` core, `PH_{L,R}_Hand`, and finger phalanges map directly to their `crates/backlot-bridge/src/bones.rs` IDs.
- Custom / `@role:aux.*` helper bones (`FACIAL_jaw`, `AUX_pelvis_canal_01`, `AUX_SPHINCTER_RING`, `AUX_LABIA_L`, `AUX_PERINEUM`) resolve deterministically via folded FNV-1a-64 (`resolve_bone_id` in Rust == `resolve_bmesh_bone_id` in Python).
