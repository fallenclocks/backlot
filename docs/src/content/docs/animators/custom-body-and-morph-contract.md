---
title: "Custom 3-Orifice Body & Corrective Morph Contract (`.bmesh` v1)"
description: "15 semantic MORPH_CHANNELS, 8 material slots, rectovaginal septum clearance, and Blender export for .bmesh v1 bodies."
---

:::caution[Offline Tooling & `DebugCutawayOnly` Live Visualization]
- **Works today offline:** Sculpting, skinning, septum validation, `.bmesh`/`.bsdf` export, and Blender OpenGL QA renders run offline.
- **In-game (`RDR2.exe`) today:** `.bmesh` bodies draw on **DirectX 12 only as a post-Present `DebugCutawayOnly` QA overlay** (not in native RAGE lighting, and `VS2` GPU deform + `VS3` VFS body swap are `offline-only`). Oral, vaginal, and anal corridor scenes have not been run live in-game yet (see [What Works in the Game Today](/animators/animator-guide/#what-works-in-the-game-today)).
:::

Backlot uses a shared custom body mesh and sparse corrective morph contract (`.bmesh` v1) between Blender (`tools/blender/backlot_body_kit.py`) and the Rust runtime (`crates/backlot-stage/src/body_mesh.rs`). All geometry, morph deltas, and `.bsdf` frames use `z_up_rh` (`+X` left, `-Y` forward, `+Z` up, meters).

For the byte-level `.bmesh` header, vertex layout, and checksum specification, see **[Binary Formats (`.bclip`, `.bsdf`, `.bmesh`)](/reference/binary-formats/)**.

---

## 1. Standardized 15 Semantic Morph Channels (`MORPH_CHANNELS`)

Create a `Basis` Shape Key (at rest, all orifices closed/tucked with every key value `= 0.0`) plus these exact Shape Key names:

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

## 2. 3-Orifice Material Slots & Rectovaginal Septum Rule

Assign material slots on the mesh in this exact order before indexing faces (`mesh.materials.clear()` resets face `material_index` to `0`):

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

**Rectovaginal Septum Rule:** Anterior vaginal (`~47°` upward toward `Z=1.01 m`) and posterior anal (`~2°` horizontal around `Z=0.905 m`) canals MUST preserve a clean tissue septum (`>= 20 mm` at rest, `>= 10 mm` at simultaneous max dilation across `vaginal_dilate`, `vaginal_labia_spread`, and `anal_dilate`) with zero self-intersection.
- Single source of truth: `SEPTUM_MIN_REST_MM = 20.0` and `SEPTUM_MIN_DILATED_MM = 10.0` in `tools/blender/backlot_body_kit.py`.
- Failing measurement (missing canal vertices or missing dilation morphs) fails the build with `kit.SeptumClearanceError`.

---

## 3. Pack Layout (`body_profile.toml` + `.bmesh` + `.bsdf` + `manifest.toml`)

See the reference showcase under `showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/`:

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
    ├── oral_{initiator,target}.bclip
    ├── vaginal_{initiator,target}.bclip
    └── anal_{initiator,target}.bclip
```

---

## 4. Blender Authoring & 1-Click Export

Inside **Blender 4.2+ / 5.3**:
1. Run `build_tier1_rig(include_probe_chain=True, clear_scene=True)` and optionally `add_orifice_helper_bones(arm_obj)` from `tools/blender/backlot_body_kit.py` (or use your own skeleton with canonical `rage9_biped_v1` names + `@role:aux.*`).
2. Sculpt or import a watertight mesh (`open_edges == 0`, `nonman_edges == 0`, max 4 weights/vertex), and author `Basis` + up to all 15 `MORPH_CHANNELS` Shape Keys (keep every `kb.value = 0.0`).
3. Export from Python or Blender:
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
4. Or generate the built-in 3-orifice reference QA pack via CLI (Windows PowerShell):
   ```powershell
   # Pure-Python headless build (fast CI)
   python tools\blender\backlot_body_kit.py `
     --build-test-pack showcase\phase1-pocs\custom-body-qa\packs\backlot.poc.custom-body-qa `
     --body-id backlot.poc.custom-body-qa --variant dual --skip-blend --include-orifice-bones

   # Or inside Blender 5.3 with full 8 materials, UVMap & 15 live Shape Keys:
   blender --background --python tools\blender\backlot_body_kit.py -- `
     --build-test-pack .\out\custom_body_pack --include-orifice-bones --save-blend .\out\mannequin.blend
   ```

---

## 5. Offline QA & Cutaway Verification

1. **Offline Validation:**
   ```powershell
   python tools\blender\test_backlot_body_kit.py; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
   cargo test -p backlot-stage body_mesh; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
   cargo run -p backlot-cli -- lint showcase\phase1-pocs\custom-body-qa\packs\backlot.poc.custom-body-qa --format json
   ```
2. **Blender Visual QA:** Render rest + dilated angles offscreen (`build_studio_custom_bodies.py` / `bpy.ops.render.opengl(write_still=True)`) and inspect the PNGs directly.
3. **Live Cutaway QA (`DebugCutawayOnly`, offline-only for Tier 2/VS3):** In DX12 RDR2 sessions, `[body_swap]` can preview `body.bmesh` as a post-Present debug cutaway (`custom-body-qa` showcase, `[F5]` / `live key 0x74`), while Tier 2 G-buffer deformation (`#20`) and VS3 VFS swaps (`#21`) remain `offline-only`.
