---
title: "Custom Body & Animation Framework Developer Guide (V2.1)"
description: "Zero-fork custom body, auxiliary helper bone, elliptical corridor, and XPBD soft-tissue integration guide."
---

This guide is for **custom-body riggers and animation framework authors** building on Backlot V2 / V2.1. It covers `@role:aux.*` helper skeletons, `[custom_landmarks]`, `[soft_tissue_profiles]`, elliptical corridors, multi-part contact synthesis, and how Tier 0 / Tier 1 / Tier 2 fall back gracefully.

:::caution[Offline-Only Features & Debug Cutaway Warning]
- **Offline tools & pose path:** Landmarks, `@role:aux.*` bone bindings, and IK/corridor solvers run offline (`audit`, `sim`, Blender) and push bone poses to RDR2 (`wired-but-unverified`).
- **Not live in-game yet (`offline-only`):** **Tier 2 GPU vertex deformation (`VS2` `DeformFieldPod`)** and **VS3 `BacklotFiDevice` VFS / `.ymt` / modular `.ydd` NPC grafting** have no live G-buffer or `fiDevice` hook yet. Custom `.bmesh` bodies currently render in RDR2 on **DirectX 12 only as a post-Present `DebugCutawayOnly` QA overlay** (not in native game lighting).
:::

Looking for a quicker zero-code `body_profile.toml`, `[[spring_bones]]`, `[garment_states]`, or `.bsdf` walkthrough? Start with [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/). For solver math and ADRs, see [`ARCHITECTURE_V2_ALGORITHMS.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md) and [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md).

### How the 22 / 46 / 62 Bone Tiers Fit Together
- **22 Core Bones:** Base `rage9_biped_v1` torso/head/arms/legs supported everywhere (`audit`, Studio, vanilla peds).
- **46 Tier-1 Kit Bones:** `22` core + `24` standardized anatomical helper bones (`backlot_body_kit.py`: `FACIAL_*`, `AUX_*` chest/belly/pelvis/probe).
- **62 Extended Canonical Bones:** `22` core + `2` hand prop sockets (`PH_L_Hand`, `PH_R_Hand`) + `38` finger phalanges (`blender-rig-spec.md`). Any extra `@role:aux.*` bones ride on top up to `256` tracks per `.bclip`.

---

## 1. Engine-Agnostic Zero-Fork Architecture

Backlot strictly separates **algorithmic intelligence** from **engine-specific memory adapters**:

```text
  [ Your Body Mod / Framework Pack ]
     ├── body_profile.toml     (custom_landmarks, soft_tissue_profiles, aux_bones, metrics_mm)
     ├── manifest.toml         (sockets, corridors, contact_archetype, spring_bones, scenes)
     └── sdfs/*.bsdf           (quantized 4,136-byte local signed-distance grids)
                  │
                  ▼
  [ Engine-Agnostic Core: backlot-bridge + backlot-stage + Blender Studio ]
     ├── RigCalibration / rig_calibration.json  (exact bijective bone frames, 62 canonical bones)
     ├── Corridor + Elliptical Funnel Solver    (anisotropic pre-entry, keep-out hyperplane)
     ├── AnatomicalSoftTissueSolver             (Tier 1 aux bones + Tier 2 GPU DeformFieldPod)
     ├── Multi-Part Contact Synthesis           (hand_body_wrap, limb_capsule_wrap, surface_press/slide)
     └── Prioritized Whole-Body IK + CoM        (Task-Priority DLS + XPBD spring chains)
                  │
       ┌──────────┴──────────┐
       ▼                     ▼
  RDR2 (RAGE 8)         GTA VI (RAGE 9)
  Thin native adapter   Thin native adapter
```

### Why Zero-Fork Works Across RDR2 (RAGE 8) and GTA VI (RAGE 9)

1. **Zero Engine Leakage in Core or Packs:** Neither `backlot-stage`, `backlot-bridge`, `tools/blender/*.py`, nor your `body_profile.toml` / `manifest.toml` embeds RDR2 bone indices, RAGE 8 tag IDs, or hardcoded memory offsets.
2. **Live `rig_calibration.json` Bijection:** Export a live skeleton's rest transforms once via `ExportRigCalibration` (or `backlot-cli live export-rig-calibration`, or 1-click **Pull Live Rig Calibration** in Blender over IPC `127.0.0.1:7879`). Backlot derives exact virtual T-pose retarget frames (`retarget_obj_rot`) so `Write -> Read -> 6-DoF Solve` composes to `< 0.1 mm` / `< 0.05 deg` identity on both A-pose and T-pose rigs.
3. **4-Tier `BodyProfileRegistry` Resolution:** Runtime profiles resolve cleanly in priority order:
   - **Tier 1:** `%LOCALAPPDATA%\Backlot\user\overrides.toml` (player `[F9]` calibration tweaks)
   - **Tier 2:** Author `body_profile.toml` matched by `AnatomyIdentityKey` (`ped_model_hashes`, `base_body_upper_hashes`, `base_body_lower_hashes`, `skeleton_sig_hashes`)
   - **Tier 3:** Pack-embedded `[[body_profiles]]`
   - **Tier 4:** Automatic live `SkeletonMetrics::from_live_world_bones` fallback
4. **Open Landmark Namespaces:** `backlot-cli lint` validates `anchor_landmark` structurally (`<namespace>.<identifier>`, ASCII alphanumeric/`_`/`.`, max 64 chars) rather than restricting packs to a closed built-in list. Your framework can publish `my_body.pelvic_entry` or `fantasy.tail_root` and any downstream scene pack can anchor directly to it.

---

## 2. Custom Landmarks, Soft-Tissue Profiles & `@role:aux.*` Tokens

All custom anatomy metadata is declared in `body_profile.toml` (schema: [`schemas/body_profile.schema.json`](/schemas/body_profile.schema.json)).

### 2.1 Standardized `@role:aux.*` Helper-Bone Registry

Map your custom skeleton's bone names to canonical `@role:aux.*` tokens under `[aux_bones]` so Backlot's solvers, spring dynamics, and soft-tissue presets drive your rig automatically regardless of your bone naming convention:

| Role Token | Category | Purpose & Solver Usage |
| :--- | :--- | :--- |
| `@role:aux.chest_l`, `@role:aux.chest_r` | Torso Soft Tissue | Bilateral chest soft-tissue displacement, cleavage parting, and coupled spring dynamics. |
| `@role:aux.glute_l`, `@role:aux.glute_r` | Pelvis / Glute | Bilateral glute parting (`glute_cleft`), seated compression, and secondary bounce. |
| `@role:aux.belly` | Torso Soft Tissue | Anterior abdomen breathing, compression, and contact yield. |
| `@role:aux.pelvis_ring_top` | Orifice Spreader Ring | Dorsal/superior perimeter bone of a pelvic orifice ring. |
| `@role:aux.pelvis_ring_bot` | Orifice Spreader Ring | Ventral/inferior perimeter bone of a pelvic orifice ring. |
| `@role:aux.pelvis_ring_l` | Orifice Spreader Ring | Left lateral perimeter bone of a pelvic orifice ring. |
| `@role:aux.pelvis_ring_r` | Orifice Spreader Ring | Right lateral perimeter bone of a pelvic orifice ring. |
| `@role:aux.labia_l`, `@role:aux.labia_r` | Orifice Labial Parting | Left/right labial spreader bones driven by `pelvic_vaginal` radial strain & creep. |
| `@role:aux.sphincter_ring` | Orifice Ring | Circumferential sphincter ring driven by `pelvic_anal` viscoelastic yield & rebound. |
| `@role:aux.perineum` | Pelvic Floor | Perineal bridge bone for smooth pelvic-floor compliance. |
| `@role:aux.genital_chain` | Multi-Bone Chain | Ordered probe/appendage chain (`chain_bones`) with XPBD collision projection. |
| `@role:aux.tail_chain` | Multi-Bone Chain | Multi-segment tail chain with XPBD distance/bending constraints & thigh/torso clearance. |
| `@role:aux.wing_l`, `@role:aux.wing_r` | Appendage | Left/right wing roots/chains for fantasy morphologies. |
| `@role:aux.cloth_hair` | Secondary Physics | Preserved cloth/hair helper bones excluded from aggressive overwrite masks. |

> **Unity Scale Rule:** Keep bone scale at `1.0` (`no per-frame scaling`) on all animated facial and soft-tissue bone overrides to prevent RAGE skeleton shear/detachment artifacts. Tissue stretching uses translation/rotation on Tier 1 helper bones (plus Tier 2 GPU vertex displacement once `VS2` is hooked live).

### 2.2 Declaring `[custom_landmarks.<name>]`

Each `[custom_landmarks.<name>]` (`CustomLandmarkSpec`) anchors a reusable anatomical frame to any bone in `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left):

| Field | Type | Default | Description |
| :--- | :--- | :--- | :--- |
| `parent_bone` | `string` | `"SKEL_Pelvis"` | Bone the landmark is rigidly attached to (canonical or custom). |
| `offset_local_m` | `[f32; 3]` | `[0.0, 0.0, 0.0]` | Bone-local offset in meters. |
| `forward_local` | `[f32; 3]` | `[0.0, -1.0, 0.0]` | Inward/approach axis in parent-bone local space. |
| `up_local` | `[f32; 3]` | `[0.0, 0.0, 1.0]` | Local up axis for elliptical orientation (`rx` lateral, `rz` up). |
| `default_opening_radii_m` | `[f32; 2]` *(opt)* | `None` | Optional `[rx_m, rz_m]` default elliptical opening half-axes. |

### 2.3 Declaring `[soft_tissue_profiles.<name>]`

Each `[soft_tissue_profiles.<name>]` (`SoftTissueProfileSpec`) configures `AnatomicalSoftTissueSolver` viscoelastic behavior and optional explicit `@role:aux.*` cluster bindings:

- **Presets (`preset`):** `"oral"`, `"pelvic_vaginal"`, `"pelvic_anal"`, `"glute_cleft"`, `"chest_cleavage"`, or `"custom"`.
- **Viscoelastic Parameters:**
  - `entry_radii_m`: Optional `[rx_m, rz_m]` elliptical opening radii.
  - `yield_threshold` *(default `0.15`)*: Normalized contact depth/force threshold before tissue yields into full opening.
  - `compliance` *(default `0.55`)*: Radial softness (`0.0` rigid .. `1.0` highly compliant).
  - `viscoelastic_creep_sec` *(default `0.25`)*: Time constant for progressive tissue relaxation under sustained stretch.
  - `viscoelastic_rebound_sec` *(default `0.35`)*: Time constant for elastic recovery after contact withdraws.
  - `tier2_bulge_gain` *(default `1.0`)*: Gain multiplier for Tier 2 GPU `DeformFieldPod` (`RadialStretch` + `CorridorBulge`).
- **Explicit Cluster Bindings (`clusters`):** Each entry (`SoftTissueClusterBinding`) binds a `role_token` (`@role:aux.*` or bone name) with `axis_local`, `max_displacement_m`, `max_rotation_deg`, `rotation_axis_local`, `gain`, and `phase_delay_sec`.

### 2.4 Custom Anatomy Example (`body_profile.toml`)

See [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/#2-standalone-drop-in-body_profiletoml--offline-mesh-calibration) for the full copy-pasteable `body_profile.toml` template (`[metrics_mm]`, `[aux_bones]`, `[custom_landmarks."acme.pelvic_entry"]`, `[soft_tissue_profiles.pelvic_primary]`, `[garment_refit]`). When authoring custom V2.1 bodies, map all orifice/perineal helper bones under `[aux_bones]` (including `@role:aux.pelvis_ring_*`, `@role:aux.labia_l/r`, `@role:aux.sphincter_ring`, and `@role:aux.perineum`) and define cluster bindings in `[soft_tissue_profiles.<name>]`.

---

## 3. Anisotropic Elliptical Pre-Entry Funnels & Keep-Out Clearance

Anatomical openings (lips, pelvic cavities, glute cleft, chest cleavage) are rarely circular cylinders, and probes frequently approach past rigid anatomical stops (nose/chin, pubic symphysis, sacrum). Backlot V2.1 extends `[sockets.<name>]` (`kind = "corridor"`) with optional backwards-compatible anisotropic funnel parameters:

| Field on `[sockets.<name>]` | Type | Purpose |
| :--- | :--- | :--- |
| `entry_radius_x_m` | `f32` *(opt)* | Lateral (`±X`) elliptical half-axis in meters (falls back to `entry_radius_m` when unset). |
| `entry_radius_z_m` | `f32` *(opt)* | Vertical (`±Z`) elliptical half-axis in meters (falls back to `entry_radius_m` when unset). |
| `funnel_depth_m` | `f32` *(opt)* | Pre-entry capture-cone depth in front of the opening (e.g., `0.08` m). |
| `funnel_flare_ratio` | `f32` *(opt)* | Outer capture-cone radius multiplier (`>= 1.0`, e.g., `2.2` widens the outer capture ellipse smoothly). |
| `keep_out_normal_local` | `[f32; 3]` *(opt)* | Unilateral clearance hyperplane normal in socket-local space keeping probes away from rigid obstructions (e.g., `[0.0, 0.0, -1.0]` below the nose). |
| `keep_out_clearance_m` | `f32` *(opt)* | Minimum standoff distance from the keep-out hyperplane in meters. |
| `entry_yield_threshold` | `f32` *(opt)* | Normalized contact force/depth threshold gating surface brush deflection vs. smooth cavity opening. |
| `anchor_landmark` | `string` *(opt)* | Built-in (`"face.mouth_center"`, `"pelvis.corridor_entry"`) or custom landmark (`"acme.pelvic_entry"`). |
| `soft_tissue_profile` | `string` *(opt)* | Links this corridor directly to a `[soft_tissue_profiles.<name>]` entry. |

```toml
[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "acme.pelvic_entry"
soft_tissue_profile = "pelvic_primary"
kind = "corridor"
contact_archetype = "orifice_seal"
entry_radius_x_m = 0.018
entry_radius_z_m = 0.032
funnel_depth_m = 0.08
funnel_flare_ratio = 2.2
keep_out_normal_local = [0.0, -0.35, -0.936]
keep_out_clearance_m = 0.018
entry_yield_threshold = 0.14
min_depth_m = 0.0
max_depth_m = 0.15
hold_aim_angle_deg = 32.0
sdf_path = "sdfs/pelvis_corridor.bsdf"

[sockets.pelvic_corridor.biomechanics]
firmness = 0.48
friction = 0.32
responsiveness = 0.65
```

---

## 4. Multi-Part Contact Synthesis & XPBD Soft-Tissue Chains

### 4.1 `contact_archetype` Synthesis

Declare `contact_archetype` on `[sockets.<name>]` to activate specialized multi-part contact solvers in `backlot-stage::contact_synth`:

| `contact_archetype` | Solver Behavior |
| :--- | :--- |
| `"hand_body_wrap"` | 15-phalanx five-finger surface conforming (`solve_five_finger_surface_wrap_into`) onto a partner's curved torso, hip, limb, or head volume. |
| `"limb_capsule_wrap"` | Full forearm/arm/calf/thigh capsule wrapping around curved partner torso, hip, or limb capsules without bone clipping. |
| `"surface_press"` | Localized normal indentation pressing into soft tissue and emitting Tier 2 GPU `SurfaceIndent` primitives. |
| `"surface_slide"` | Tangential sliding traction combining LuGre skin drag with Tier 2 `SurfaceIndent` + `SurfaceDrag` primitives. |
| `"orifice_seal"` | Perimeter seal compliance around an elliptical orifice opening normal paired with `AnatomicalSoftTissueSolver`. |

### 4.2 XPBD Chain Collision & Secondary Spring Settings

Multi-bone appendage and soft-tissue chains (`@role:aux.genital_chain`, `@role:aux.tail_chain`, `@role:aux.chest_l/r`, `@role:aux.glute_l/r`) combine second-order `[[spring_bones]]` dynamics with XPBD distance/bending projection against actor torso, pelvis, and thigh capsules/ellipsoids so chains never clip through thighs or the pelvis during crouches or paired poses (see [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/) for the copy-pasteable `[[spring_bones]]` block):

- Always set `target_role` on role-specific springs and `[[contact_drivers]]` so multi-actor scenes never bleed one actor's secondary motion onto another.
- Use `soft_clamp = true` for smooth compression near `max_offset_mm`, and `adaptive_damping = true` to suppress high-frequency chatter during fast transitions.
- Leave `squash_strength = 0.0` (default) on facial/orifice bones so bone scale stays at `1.0`.

---

## 5. Baking `.bsdf` Local SDFs & Tier 1 Rigs (`backlot_body_kit.py`)

For Blender add-on installation and headless CLI generation (`--build-test-pack`), see [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/#generate-body_profiletoml--tier-1-rigs-automatically-zero-manual-measurement) and [tools/blender/README.md](https://github.com/fallenclocks/backlot/blob/main/tools/blender/README.md).

---

## 6. Graceful Tier 0 -> Tier 1 -> Tier 2 Degradation

| Tier | Rig Capabilities Present | Behavior (Offline / Future `VS2`) |
| :--- | :--- | :--- |
| **Tier 0 (Vanilla / Base)** | Standard RAGE biped skeleton only (no custom `@role:aux.*` bones). | Corridor alignment, elliptical funnel, keep-out hyperplane, and whole-body IK run; Tier 1 aux bindings no-op. Tier 2 GPU `DeformFieldPod` vertex deform is **`offline-only`** until `VS2` G-buffer hook lands. |
| **Tier 1 (Auxiliary Helper Rig)** | Skeleton provides `@role:aux.*` ring/spreader/chain bones (or facial `sub1` bones). | `AnatomicalSoftTissueSolver` drives bone-level parting, hinging, creep/rebound, and XPBD chain collision; bone overrides push live (`wired-but-unverified`). |
| **Tier 2 (GPU Vertex Deform — `offline-only`)** | 64-byte `DeformFieldPod` (`backlot_tier2_deform.hlsl`, DXIL/SPIR-V). | Evaluates `RadialStretch`, `CorridorBulge`, `SurfaceIndent`, and `SurfaceDrag` in offline compute tests (`global_deform_queue()` has no live RAGE G-buffer reader yet — see [#20](https://github.com/fallenclocks/backlot/issues/20)). |

---

## 7. Validation & Conformance Checklist

```powershell
# 1. Lint body_profile.toml and manifest.toml
cargo run -p backlot-cli -- lint packs\<your.pack>\body_profile.toml --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo run -p backlot-cli -- lint packs\<your.pack>\manifest.toml --format json; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# 2. Audit across body-size stress matrix (5'0" Skinny to 6'5" Heavy)
cargo run -p backlot-cli -- audit packs\<your.pack> --matrix fast --render-sheet .\out\audit_sheets --format json
```

Preview 22-bone proxy rigs & `GarmentRefitMode` in 3D Live Studio (`cargo run -p backlot-cli -- studio --packs-dir .\packs`), or test `.bmesh`/morphs in Blender OpenGL and in-game DX12 `DebugCutawayOnly` (`[F9]`).

---

## 8. Planned VS3 `fiDevice` VFS & NPC Grafting (`offline-only`)

Backlot **VS3** (`crates/backlot-vfs`, `crates/backlot-stage::npc_graft`, currently `offline-only` pending [#21](https://github.com/fallenclocks/backlot/issues/21)) is designed to layer custom bodies onto vanilla NPCs without touching `.rpf` archives:
1. Preloaded immutable RSC7 overrides (`BacklotFiDevice`) + lazy XML delta patching for `metapeds.ymt`.
2. CPU-side staged `bodies_lower` / `bodies_upper` surface inspection + skin-matched modular grafting (or automatic `ZeroGraftNativeBind` when a target mesh already models >= 12 corridor vertices).

For implementation details, see [Universal Architecture](/contributing/architecture/) and [Native Deformation (VS2)](/contributing/native-deformation-and-rendering/).