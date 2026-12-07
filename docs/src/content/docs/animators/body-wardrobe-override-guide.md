---
title: "Body & Wardrobe Override Pack Guide (Zero-Code)"
description: "Zero-code manifest.toml overrides for typed sockets, .bsdf SDF grids, contact drivers, spring bones, and semantic garment states."
---

Author custom body proportions, typed sockets, `.bsdf` local signed-distance grids, reactive bone drivers, spring bones, and semantic garment state transitions in a **data-only `manifest.toml` pack** — zero Lua or C++ required.

:::caution[Offline vs. In-Game Status Today]
- **Works in `lint`, `audit`, and `sim` today:** All `body_profile.toml`, `[sockets]`, `.bsdf`, `[[spring_bones]]`, and `[garment_states]` rules validate and simulate offline.
- **In-game (`RDR2.exe` Story Mode) today:** Scene `wearable_state`, `component_swap`, and `remove_category` actions are `wired-but-unverified`. `expression_squash`, `sub_mesh_mask`, `VS3` `BacklotFiDevice` `.ymt`/`.ydd` virtual mounting, and `[F9]` soft-tissue visual deform are **`offline-only`** today (see [Known Gaps](/contributing/roadmap/#known-gaps)).
:::

Because Backlot resolves `[sockets.<name>]`, `[[contact_drivers]]`, `[[spring_bones]]`, and `[garment_states.<id>]` across loaded packs in dependency order (`E0203` explicitly permits socket-, driver-, spring-bone-, and garment-only packs), animation packs and plugins adapt automatically to custom body profiles.

---

## 1. Copy-Pasteable Zero-Code Override Pack (`manifest.toml`)

```toml
schema_version = 1

[pack]
id = "acme.body-wardrobe-override"
name = "Acme Body & Wardrobe Override"
version = "1.0.0"

# 1. Typed Sockets + Optional Pre-Baked Local SDF (.bsdf)
[sockets.oral_cavity]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.095, -0.038]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.028
min_depth_m = 0.0
max_depth_m = 0.14
curve_bend_deg = [12.0, 0.0]
sdf_path = "sdfs/head_proxy.bsdf"

[sockets.pelvic_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.08, -0.04]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["GEN_Base", "GEN_Mid", "GEN_Tip"]
segment_radii_m = [0.020, 0.019, 0.016]
max_bend_per_joint_deg = 22.0

[sockets.upper_chest_soft]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.13, 0.0]
proxy_part = "chest"
kind = "surface_patch"
patch_radii_m = [0.11, 0.06, 0.09]
compliance = 0.75
max_squish_mm = 28.0

# 2. Contact-Driven Facial / Soft-Tissue Deformations
[[contact_drivers]]
id = "oral_jaw_and_cheek"
source_socket = "oral_cavity"
inputs = ["depth_m", "radial_strain", "radial_offset_x"]
targets = [
  { bone = "FACIAL_jaw", channel = "rot_x_deg", curve = [[-0.02, 0.0], [0.01, 24.0], [0.10, 32.0]], scale_by = "radial_strain" },
  { bone = "FACIAL_L_Cheek", channel = "pos_x_mm", source = "radial_offset_x_pos", gain = 0.85, clamp = [0.0, 14.0] },
]

# 3. Second-Order Spring Bones & XPBD Chain Collision Settings
[[spring_bones]]
id = "chest_secondary"
bone = "@role:aux.chest_l"
target_role = "receiver"
freq_hz = 4.2
damping = 0.55
max_offset_mm = 18.0
max_rot_deg = 12.0
soft_clamp = true
adaptive_damping = true
coupled_with = "@role:aux.chest_r"
coupling_strength = 0.35

# 4. Semantic Garment State Table (Worn -> Open -> Displaced -> Removed)
# Supports engine-agnostic `GarmentActionKind` (`wearable_state`, `expression_squash`,
# `sub_mesh_mask`, `component_swap`, `remove_category`) and `GarmentRefitMode`
# (`natural`, `compressed`, `squished`, `rigid_armor`).
[garment_states.heavy_coat]
slot = "outerwear"
worn_drawable_id = 12
worn_thickness_mm = 14.0
worn_refit_mode = "compressed"
open = { drawable_id = 13, texture_id = 0, thickness_mm = 10.0, refit_mode = "squished", action = { kind = "wearable_state", state_hash = 305419896 }, exposes_flags = [] }
displaced = { drawable_id = 14, texture_id = 0, thickness_mm = 6.0, refit_mode = "natural", action = { kind = "sub_mesh_mask", hide_chunk_bits = 12 }, exposes_flags = ["EXPOSED_TORSO"] }
removed = { drawable_id = 0, texture_id = 0, thickness_mm = 0.0, refit_mode = "natural", action = { kind = "component_swap", item_hash = 0, drawable_id = 0, texture_id = 0, drop_as_prop = true }, exposes_flags = ["EXPOSED_TORSO"] }
```

### Engine-Agnostic `GarmentActionKind` & `GarmentRefitMode`

| `GarmentActionKind` (`kind = ...`) | Fields | When to Use |
| :--- | :--- | :--- |
| `wearable_state` | `state_hash: u32` | RAGE 8/9 native wearable state toggles (collar open, coat unbuttoned, sleeves rolled). |
| `expression_squash` | `expression_id: u32`, `value: f32` | Body-expression squash/shrink morphs under tight garments without swapping meshes. |
| `sub_mesh_mask` | `hide_chunk_bits: u32` | Mask specific drawable sub-mesh chunks cleanly when partially displaced. |
| `component_swap` | `item_hash`, `drawable_id`, `texture_id`, `drop_as_prop` | Classic component/drawable swap with optional ground prop drop on removal. |
| `remove_category` | `category_hash: u32`, `drop_as_prop: bool` | Remove an entire RAGE wardrobe category cleanly. `category_hash = 0` removes the categories the engine backend maps to the rule's `slot` (table below). |

#### Garment slot to RDR2 wardrobe category

Slot names and numeric ids are defined once (`GarmentSlotId` in `backlot-bridge`) and are the same in manifests, Lua (`host.set_garment_state`), the C-ABI and the engine backend. On the RDR2 testbed, `wearable_state` and `remove_category` with `category_hash = 0` act on these MetaPed categories only:

| Slot (id) | RDR2 categories |
| :--- | :--- |
| `hat` (0) | `hats` |
| `eyewear` (1) | `eyewear` |
| `mask` (2) | `masks`, `masks_large` |
| `outerwear` (3) | `coats_closed`, `coats`, `ponchos`, `cloaks` |
| `top` (4) | `shirts_full`, `dresses` |
| `under_top` (5) | none — the action fails as unsupported and changes nothing |
| `bottom` (6) | `pants`, `skirts`, `chaps` |
| `under_bottom` (7) | none — unsupported |
| `footwear` (8) | `boots`, `spurs` |
| `gloves` (9) | `gloves`, `gauntlets` |
| `accessory` (10) | none — unsupported |

Vests, neckwear, belts and satchels belong to no slot; target them with `remove_category` and an explicit `category_hash`. This mapping is covered by offline tests only and has not been verified in the running game.

| `GarmentRefitMode` | Radial / Anterior / Spring Behavior |
| :--- | :--- |
| `natural` *(default)* | Unrestrained base silhouette (`1.0x` radii, `1.0x` spring amplitude). |
| `compressed` | Tight corset / vest compression (`0.88x` radial, `0.84x` anterior, `0.42x` spring amplitude, `1.45x` damping). |
| `squished` | Snug form-fitting wrap (`0.93x` radial, `0.90x` anterior, `0.65x` spring amplitude). |
| `rigid_armor` | Hard shell plate (`1.04x` radial, `0.05x` spring amplitude, `2.50x` damping). |

---

## 2. Standalone Drop-In `body_profile.toml` & Offline Mesh Calibration

Body mod authors can ship a standalone `body_profile.toml` (schema: [`schemas/body_profile.schema.json`](/schemas/body_profile.schema.json)) — or embed `[[body_profiles]]` inside `manifest.toml` — to declare asymmetric directional anterior/posterior chest, belly, and pelvis thicknesses, CBPC-style `[weight_morph]` deltas, `[aux_bones]` (`@role:aux.*`), per-body sockets, `.bsdf` overrides, and `[garment_refit]` profiles:

```toml
#:schema ../../schemas/body_profile.schema.json
schema_version = 1

[body]
id = "acme.athletic-v1"
name = "Acme Athletic Body"
version = "1.0.0"

[metrics_mm]
pelvis_height_mm = 930
shoulder_height_mm = 1445
shoulder_width_mm = 410
chest_anterior_mm = 185
chest_posterior_mm = 95
chest_width_mm = 355
belly_anterior_mm = 130
belly_posterior_mm = 90
waist_width_mm = 285
pelvis_anterior_mm = 110
pelvis_posterior_mm = 165
hip_width_mm = 375
arm_radius_mm = 45
thigh_radius_mm = 85

[aux_bones]
"@role:aux.chest_l" = "JIG_Breast_L"
"@role:aux.chest_r" = "JIG_Breast_R"
"@role:aux.glute_l" = "Glute_L"
"@role:aux.glute_r" = "Glute_R"
"@role:aux.belly" = "AUX_belly_C"
"@role:aux.pelvis_ring_top" = "AUX_pelvis_orifice_T"
"@role:aux.pelvis_ring_bot" = "AUX_pelvis_orifice_B"
"@role:aux.pelvis_ring_l" = "AUX_pelvis_orifice_L"
"@role:aux.pelvis_ring_r" = "AUX_pelvis_orifice_R"
"@role:aux.labia_l" = "AUX_labia_L"
"@role:aux.labia_r" = "AUX_labia_R"
"@role:aux.sphincter_ring" = "AUX_sphincter_ring"
"@role:aux.perineum" = "AUX_perineum"
"@role:aux.genital_chain" = "AUX_genital_01"

[custom_landmarks."acme.pelvic_entry"]
parent_bone = "SKEL_Pelvis"
offset_local_m = [0.0, -0.055, -0.095]
forward_local = [0.0, 0.25, 0.968]
up_local = [0.0, -0.968, 0.25]
default_opening_radii_m = [0.018, 0.032]

[soft_tissue_profiles.pelvic_primary]
preset = "pelvic_vaginal"   # oral | pelvic_vaginal | pelvic_anal | glute_cleft | chest_cleavage | custom
entry_radii_m = [0.018, 0.032]
yield_threshold = 0.14
compliance = 0.62
viscoelastic_creep_sec = 0.28
viscoelastic_rebound_sec = 0.40
tier2_bulge_gain = 1.0
clusters = [
  { role_token = "@role:aux.labia_l", axis_local = [1.0, 0.0, 0.0], max_displacement_m = 0.014, max_rotation_deg = 12.0, rotation_axis_local = [0.0, 1.0, 0.0], gain = 1.0, phase_delay_sec = 0.02 },
  { role_token = "@role:aux.labia_r", axis_local = [-1.0, 0.0, 0.0], max_displacement_m = 0.014, max_rotation_deg = -12.0, rotation_axis_local = [0.0, 1.0, 0.0], gain = 1.0, phase_delay_sec = 0.02 },
]

[garment_refit]
default_mode = "natural"
```

> **V2.1 Universal Custom Anatomy:** For complete documentation of `[custom_landmarks.<name>]`, `[soft_tissue_profiles.<name>]`, anisotropic elliptical pre-entry funnels, `contact_archetype`, XPBD chain collision against torso/pelvis/thigh volumes, and graceful Tier 0 -> Tier 1 -> Tier 2 degradation, see [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/).

### Generate `body_profile.toml` & Tier 1 Rigs Automatically (Zero Manual Measurement!)

1. **Offline CLI Auto-Calibrator (`backlot-cli calibrate-mesh`):**
   ```powershell
   # From any Wavefront .obj mesh (auto-detects Y-up vs Z-up and cm vs meters) or JSON skeleton/bounds dump:
   cargo run -p backlot-cli -- calibrate-mesh path\to\custom_body.obj `
     --body-id acme.athletic-v1 --name "Acme Athletic Body" `
     --out packs\acme.athletic\body_profile.toml; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

   # Lint standalone body_profile.toml files directly:
   cargo run -p backlot-cli -- lint packs\acme.athletic\body_profile.toml --format json
   ```
2. **Blender 1-Click Export (`N-Panel -> Backlot -> Export body_profile.toml`):** Measures the selected character mesh along canonical `SKEL_*` bones (95th-percentile anterior/posterior/lateral/limb slices), auto-classifies `@role:aux.*` bones, and writes a lint-clean `body_profile.toml`.
3. **Blender Tier 1 Body Kit (`tools/blender/backlot_body_kit.py`):**
   - **If you're new to Blender (4.2+ / 5.x):** Open **Edit -> Preferences -> Add-ons**, click the **`▾`** dropdown arrow (top-right) -> **Install from Disk...**, and select `tools\blender\backlot_body_kit.py`. Then hover the 3D Viewport, press **`N`** to open the Sidebar, and click the **`Backlot Body Kit`** vertical tab.
   - From that panel you can click in order: **Build Tier 1 Rig (46 Bones)** -> optionally **Add Orifice/Spreader Ring Bones** -> **Build Tier 1 Test Mannequin** (or use your own mesh) -> **1-Click Bind Tier 1 Weights (Max 4)** -> **Add Custom Landmark Empty** / **Add Soft-Tissue Profile** -> **1-Click Export Tier 1 Body Pack**.

![Backlot Tier 1 Body Kit N-Panel alongside the 46-bone Tier 1 rig](../../../assets/blender/blender-body-kit-panel.png)

   - Or generate a complete lint-clean pack headlessly from PowerShell (with baked `.bsdf` grids and `body_profile.toml`, no Blender GUI needed):
   ```powershell
   python tools\blender\backlot_body_kit.py --build-test-pack .\out\tier1_body_pack --variant dual
   ```
4. **Offline 3D Live Studio (`backlot-cli studio`):** Preview asymmetric directional volumes & live `GarmentRefitMode` (`Natural / Compressed / Squished / RigidArmor`), then click **Export `body_profile.toml`** in the left sidebar.

---

## 3. In-Game `[F9]` Body Calibrator

Press **`[F9]`** in-game (`wired-but-unverified`) to open Backlot's **27-row Creator Overlay & Live Body Calibrator**:
* Toggle **Body Proxy Wireframe** and **Corridor Debug Wireframe** overlay graphics.
* Adjust 6 anatomical regions live in **5 mm increments**: `Chest Ant`, `Chest Post`, `Belly Ant`, `Pelvis Ant`, `Hip Width`, and `Limb Radius`.
* Click **Save User Calibration** to persist per-anatomy overrides cleanly to `%LOCALAPPDATA%\Backlot\user\overrides.toml`, or **Export Author `body_profile.toml`** to emit a redistributable profile file for your body mod.

---

## 4. Baking `.bsdf` Local SDFs from Blender

For complex face/jaw, torso, or prop surfaces where coarse ellipsoids/capsules are not accurate enough:

1. In Blender (`tools/blender/backlot_export.py` enabled), select your mesh and a `SOCKET_*` Empty.
2. Open **3D Viewport -> Sidebar (`N`) -> Backlot -> Bake Local SDF**.
3. Blender samples a bone-local 3D signed-distance grid (`4,136` bytes — see [Binary Formats](/reference/binary-formats/)) into `sdfs/<socket_name>.bsdf` and populates `sdf_path` on the socket.

---

## 5. Validate, Package & Check `VS3` Design Notes

```powershell
# Validate pack manifest syntax, socket bounds, garment flags, and relative .bsdf paths
cargo run -p backlot-cli -- lint packs\<your.pack>\manifest.toml --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Validate a standalone body_profile.toml
cargo run -p backlot-cli -- lint packs\<your.pack>\body_profile.toml --format json
```

When ready to share, package with `backlot-cli package` (see [Packaging & Publishing Your Mod](/start/packaging-your-mod/)).

> **Planned VS3 Wardrobe Features (`offline-only` today):** MetaPed category swaps (`[body_swap]` slots for bare lower/upper fallbacks), `expression_squash`, and `sub_mesh_mask` chunk hiding are parsed and tested offline, waiting on the live `fiDevice` VFS hook (`#21`) to reach `RDR2.exe`.