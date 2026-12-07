---
title: "Custom 3-Orifice Body & Corrective Morph Contract (`.bmesh` v1)"
description: "Bit-identical .bmesh v1 geometry, 15 semantic MORPH_CHANNELS, and rectovaginal septum clearance invariants."
---

Backlot supports a cross-tool skinned body mesh and sparse corrective morph contract (`.bmesh` v1) shared bit-identically between Blender (`tools/blender/backlot_body_kit.py`) and the Rust runtime (`crates/backlot-stage/src/body_mesh.rs`).

All geometry, skeleton inverse-bind matrices, morph deltas, and `.bsdf` corridor frames use canonical `z_up_rh` coordinates (`+X` character left, `-Y` forward, `+Z` up, meters) with zero engine-specific bone hashes, skeleton indices, or model names.

---

## 1. Pack Layout (`body_profile.toml` + `.bmesh` + `.bsdf` + `manifest.toml`)

A complete custom 3-orifice body pack lives in a standard Backlot pack folder (see the self-contained reference showcase at `showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/`):

```text
<pack_dir>/
├── manifest.toml                 # Scene definitions, contact rules, socket bindings, .bclip references
├── body_profile.toml             # [metrics_mm], [aux_bones], [sockets.*], [sdf_overrides], [body_swap]
├── body.bmesh                    # Binary skinned mesh + 4-bone LBS palette + 15 sparse corrective morphs
├── sdfs/
│   ├── head_oral.bsdf            # SKEL_Head-local oral cavity signed distance grid
│   ├── vaginal_corridor.bsdf     # SKEL_Pelvis-local ~47 deg anterior vaginal corridor SDF
│   ├── anal_corridor.bsdf        # SKEL_Pelvis-local posterior anal corridor SDF
│   └── pelvis_corridor.bsdf      # Compatibility pelvic corridor SDF
└── clips/
    ├── oral_{initiator,target}.bclip      # BCLP v1 oral insertion showcase clips
    ├── vaginal_{initiator,target}.bclip   # BCLP v1 vaginal insertion showcase clips
    └── anal_{initiator,target}.bclip      # BCLP v1 posterior anal insertion showcase clips
```

---

## 2. `.bmesh` v1 Binary Wire Specification

All multi-byte integers and IEEE-754 floats are **little-endian**. Checksums use **FNV-1a-64** (`offset_basis = 0xcbf29ce484222325`, `prime = 0x00000100000001b3`).

| Section | Count / Size | Layout |
|---|---|---|
| **Header** | `24 B` | `magic: [u8; 4] = "BMES"`, `version: u16 = 1`, `flags: u16 = 0`, `vertex_count: u32`, `index_count: u32`, `bone_count: u16`, `morph_count: u16`, `material_count: u16`, `reserved: u16 = 0` |
| **Bone Palette** | `bone_count * 68 B` | `canonical_bone_id: u16`, `pad: u16 = 0`, `inv_bind_mat4: [f32; 16]` (column-major) |
| **Rest Vertices** | `vertex_count * 64 B` | `pos: [f32; 3]`, `normal: [f32; 3]`, `uv: [f32; 2]`, `bone_ids: [u16; 4]` (palette indices), `bone_weights: [f32; 4]`, `region_mask: u32` (`DEFORM_REGION_*`), `material_id: u8`, `pad: [u8; 3]` |
| **Indices** | `index_count * 4 B` | `u32` triangle index list (`index_count % 3 == 0`) |
| **Morph Targets** | `morph_count` blocks | `name_len: u16`, `delta_count: u32`, UTF-8 `name`, followed by `delta_count * 28 B`: `(vert_idx: u32, dpos: [f32; 3], dnorm: [f32; 3])` |
| **Trailer** | `8 B` | `u64` FNV-1a-64 over all preceding bytes |

### Runtime Vertex Buffer Parity (`SkinnedMeshVertex`)

`skin_and_morph_bmesh()` in `crates/backlot-stage/src/body_mesh.rs` evaluates sparse morph deltas in **rest space** first, normalizes, and applies 4-bone Linear Blend Skinning via `bone_world_mat * inv_bind_mat4`, outputting 32-byte `#[repr(C)]` `SkinnedMeshVertex` records (`pos: [f32; 3]`, `region_mask: u32`, `normal: [f32; 3]`, `material_id: u32`) matching `DeformVertexPod` in `shaders/backlot_tier2_deform.hlsl` byte-for-byte.

### Canonical Bone ID Resolution

- Canonical `rage9_biped_v1` core, `PH_{L,R}_Hand`, and finger phalanges map directly to their `crates/backlot-bridge/src/bones.rs` IDs.
- Custom / `@role:aux.*` helper bones (e.g., `FACIAL_jaw`, `AUX_pelvis_canal_01`, `AUX_SPHINCTER_RING`, `AUX_LABIA_L`, `AUX_PERINEUM`) resolve deterministically via folded FNV-1a-64 (`resolve_bone_id` in Rust == `resolve_bmesh_bone_id` in Python).

---

## 3. Standardized 15 Semantic Morph Channels (`MORPH_CHANNELS`)

Order and exact UTF-8 names expected by both `body_mesh.rs` and Blender Shape Keys:

| Index | Shape Key / Morph Name | Region | Anatomical Driver in `solve_body_morph_weights` |
|---:|---|---|---|
| `0` | `oral_open_jaw` | Oral | Smoothly drops mandible / lower lip with rim radius & engagement |
| `1` | `oral_dilate` | Oral | Radial aperture match: `clamp((rim_radius - rest_radius) / (max_safe - rest_radius))` |
| `2` | `oral_lip_seal_o` | Oral | Anterior lip puckering & corner O-seal while engaged inside canal |
| `3` | `oral_drag_in` | Oral | Viscoelastic inward axial lip drag when `axial_vel_mps > 0` |
| `4` | `oral_evert_out` | Oral | Outward rim eversion during extraction (`axial_vel_mps < 0`) |
| `5` | `cheek_bulge_l` | Oral | Left (`+X`) buccinator distention scaled by positive `lateral_offset_m` |
| `6` | `cheek_bulge_r` | Oral | Right (`-X`) buccinator distention scaled by negative `lateral_offset_m` |
| `7` | `vaginal_dilate` | Vaginal | Introitus & upper canal radial stretch to match probe shaft radius |
| `8` | `vaginal_labia_spread` | Vaginal | Bilateral outward labial rim separation on engagement |
| `9` | `vaginal_drag_in` | Vaginal | Viscoelastic inward introitus drag on inward stroke |
| `10` | `vaginal_evert_out` | Vaginal | Gentle introitus eversion on outward extraction |
| `11` | `belly_bulge` | Vaginal | Smooth anterior (`-Y`) lower-abdomen contour swell at deep insertion (`normalized_depth > 0.55`) |
| `12` | `anal_dilate` | Anal | Radial sphincter ring & internal canal dilation |
| `13` | `anal_drag_in` | Anal | Inward perianal puckering & rim traction on inward stroke |
| `14` | `anal_evert_out` | Anal | Outward rolled sphincter eversion on withdrawal |

---

## 4. 3-Orifice Material & Septum Contract

Procedural and artist-authored bodies assign up to 8 semantic material IDs so visual QA tools and shaders distinguish exterior skin from orifice rims and recessed mucosal canals cleanly:

| `material_id` | Token | Purpose |
|---:|---|---|
| `0` | `MAT_SKIN` | Exterior skin (torso, head exterior, perineum) |
| `1` | `MAT_ORAL_LIP` | Oral vermilion lip ring |
| `2` | `MAT_ORAL_MUCOSA` | Recessed oral cavity & oropharynx (`-Y -> +Y`) |
| `3` | `MAT_VAGINAL_RIM` | Anterior labial / introitus rim bevel |
| `4` | `MAT_VAGINAL_CANAL` | Steeper ~47° upward-inward vaginal canal |
| `5` | `MAT_ANAL_RIM` | Posterior rolled sphincter margin inside gluteal cleft |
| `6` | `MAT_ANAL_CANAL` | Posterior horizontal-inward anal canal (`+Y -> -Y`) |
| `7` | `MAT_LIMBS` | Arms, hands, legs, and feet |

**Rectovaginal Septum Rule:** Anterior vaginal (`~47°` upward toward `Z=1.01 m`) and posterior anal (`~2°` horizontal around `Z=0.905 m`) canals MUST preserve a clean anatomical tissue septum (`>= 20 mm` at rest, `>= 10 mm` at simultaneous max dilation) with zero self-intersection.

- **Single source of truth:** `SEPTUM_MIN_REST_MM = 20.0` and `SEPTUM_MIN_DILATED_MM = 10.0` in `tools/blender/backlot_body_kit.py`. The studio builder (`build_studio_custom_bodies.py`) and `test_backlot_body_kit.py` both call `kit.measure_septum_clearance_mm` + `kit.assert_septum_clearance`; no other file carries its own number.
- **What is measured:** the smallest vertex-to-vertex distance between the vaginal-canal and anal-canal vertex sets of the unposed mesh, once with every morph at `0.0` (rest) and once with `vaginal_dilate`, `vaginal_labia_spread`, and `anal_dilate` (`kit.SEPTUM_DILATION_MORPHS`) all at `1.0` (dilated).
- **Provenance:** both minimums are authored constants with no recorded derivation. They are not scaled by body height, canal radius, probe radius, or `.bsdf` voxel size, and they are a regression guard on mesh geometry, not a proof of non-intersection.
- **Fail closed:** a body that has both canals but whose septum cannot be measured (no canal vertices, or any of the three dilation morphs missing) fails with `kit.SeptumClearanceError` exactly like a body that is too thin. Only a body with no vaginal/anal canal pair skips the check.

---

## 5. Blender Authoring & 1-Click Export

Inside **Blender 4.x / 5.3**:
1. Run `build_tier1_rig(include_probe_chain=True, clear_scene=True)` and optionally `add_orifice_helper_bones(arm_obj)` from `tools/blender/backlot_body_kit.py` (or use your own skeleton following canonical `rage9_biped_v1` names + `@role:aux.*`).
2. Sculpt or import any watertight body mesh, assign Vertex Groups (normalized to max 4 weights/vertex), and author a `Basis` Shape Key plus any subset (ideally all 15) of `MORPH_CHANNELS`.
3. Export via Python or Blender operator:
   ```python
   import backlot_body_kit as kit
   report = kit.export_body_pack(
       out_dir=Path("my_pack"),
       mesh_obj=bpy.data.objects["MyCustomBody"],
       arm_obj=bpy.data.objects["MyArmature"],
       body_id="author.custom-body",
       include_orifice_bones=True,
   )
   ```
4. Or generate the built-in 3-orifice reference QA pack via CLI:
   ```powershell
   # Pure-Python headless build (fast CI)
   python tools/blender/backlot_body_kit.py `
     --build-test-pack showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa `
     --body-id backlot.poc.custom-body-qa --variant dual --skip-blend --include-orifice-bones

   # Or inside Blender 5.3 with full 8 materials, UVMap, & 15 live Shape Keys:
   blender --background --python tools/blender/backlot_body_kit.py -- `
     --build-test-pack out/custom_body_pack --include-orifice-bones --save-blend out/mannequin.blend
   ```

---

## 6. Live A/B Testing Protocol (Vanilla NPCs vs. Custom `.bmesh` Bodies)

1. **Pack Verification (Offline):**
   - Run `python tools/blender/test_backlot_body_kit.py` (verifies all 15 morphs, 8 materials, septum clearance, `.bmesh` v1 binary roundtrip, tamper guards, and `.bsdf` corridors) and `python tools/blender/test_backlot_export.py -k body_kit`.
   - Once wired into `crates/backlot-stage/src/lib.rs`, run `cargo test -p backlot-stage body_mesh` (verifies Rust binary decode, `solve_body_morph_weights`, `skin_and_morph_bmesh`, and 32-byte `SkinnedMeshVertex` layout) and `backlot-cli lint` / `backlot-cli audit` against `showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa`.
2. **A/B Comparison in Live Scene Sessions:**
   - **Baseline A (Vanilla NPC — Tier 2 Fallback, currently offline-only for GPU mesh deform):** Set `tier2_fallback_on_unmatched = true` with an unswapped story/vanilla ped (`[body_swap]` bypassed). Corridor engagement computes `AnatomicalFacialSolver`, `AnatomicalSoftTissueSolver`, and GPU `DeformFieldPod` stretch/pushout (`Tier 2`); on live RDR2 today, bone overrides (jaw, lips, cheeks) reach the game while `global_deform_queue()` has no live G-buffer reader yet (`VS2`, `#20`).
   - **Variant B (Custom Swapped `.bmesh` Body — Tier 1):** Enable `[body_swap]` for the same actor ID / `base_body_*_hashes`, loading `body.bmesh`, `body_profile.toml`, and `sdfs/{head_oral,vaginal_corridor,anal_corridor}.bsdf`. Play all three showcase scenes in order:
     1. `oral_insertion_qa` (`tonic_vial_tip` -> `mouth_entry`): verify jaw drop (`oral_open_jaw`), lip O-seal (`oral_lip_seal_o`), radial match (`oral_dilate`), axial drag/eversion (`oral_drag_in`/`oral_evert_out`), and asymmetric `cheek_bulge_l`/`r`.
     2. `vaginal_insertion_qa` (`pelvis_probe` -> `vaginal_entry`): verify labial separation (`vaginal_labia_spread`), canal dilation (`vaginal_dilate`), viscoelastic stroke traction, and deep `belly_bulge`.
     3. `anal_insertion_qa` (`pelvis_probe_anal` -> `anal_entry`): verify posterior cleft approach, `anal_dilate`, sphincter traction (`anal_drag_in`/`anal_evert_out`), and intact rectovaginal septum with zero bleed into `vaginal_corridor`.