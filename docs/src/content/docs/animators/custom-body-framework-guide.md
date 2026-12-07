---
title: "Custom Body & Animation Framework Developer Guide (V2.1)"
description: "Zero-fork custom body, auxiliary helper bone, elliptical corridor, and XPBD soft-tissue integration guide."
---

This guide is for **third-party body-mod authors, custom-anatomy riggers, and animation framework developers** building on Backlot V2 / V2.1. It explains how to plug custom body meshes, auxiliary helper skeletons, custom anatomical landmarks, elliptical soft-tissue corridors, multi-part contact synthesis, and `.bsdf` signed-distance volumes into Backlot's engine-agnostic runtime **without forking core engine code**.

For architecture details and solver equations, see [`ARCHITECTURE_V2_ALGORITHMS.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md) and [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md). For quick zero-code body & wardrobe overrides, see [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/).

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

> **Hard Unity Scale Invariant:** Backlot strictly enforces `local_scale: None` (`scale_uniform == 1.0`) on all animated facial and soft-tissue bone overrides to prevent RAGE skeleton shear/detachment artifacts. All tissue stretching uses translation/rotation on Tier 1 helper bones plus Tier 2 GPU `DeformFieldPod` vertex displacement.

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

### 2.4 Complete `body_profile.toml` Example

```toml
#:schema ../../schemas/body_profile.schema.json
schema_version = 1

[body]
id = "acme.universal-body-v2"
name = "Acme Universal Custom Body"
version = "2.1.0"

[aux_bones]
"@role:aux.chest_l" = "AUX_chest_L"
"@role:aux.chest_r" = "AUX_chest_R"
"@role:aux.glute_l" = "AUX_glute_L"
"@role:aux.glute_r" = "AUX_glute_R"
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
preset = "pelvic_vaginal"
entry_radii_m = [0.018, 0.032]
yield_threshold = 0.14
compliance = 0.62
viscoelastic_creep_sec = 0.28
viscoelastic_rebound_sec = 0.40
tier2_bulge_gain = 1.0
clusters = [
  { role_token = "@role:aux.labia_l", axis_local = [1.0, 0.0, 0.0], max_displacement_m = 0.014, max_rotation_deg = 12.0, rotation_axis_local = [0.0, 1.0, 0.0], gain = 1.0, phase_delay_sec = 0.02 },
  { role_token = "@role:aux.labia_r", axis_local = [-1.0, 0.0, 0.0], max_displacement_m = 0.014, max_rotation_deg = -12.0, rotation_axis_local = [0.0, 1.0, 0.0], gain = 1.0, phase_delay_sec = 0.02 },
  { role_token = "@role:aux.pelvis_ring_top", axis_local = [0.0, -1.0, 0.0], max_displacement_m = 0.012, max_rotation_deg = 0.0, gain = 0.9, phase_delay_sec = 0.0 },
  { role_token = "@role:aux.perineum", axis_local = [0.0, 0.6, -0.8], max_displacement_m = 0.010, max_rotation_deg = 0.0, gain = 0.85, phase_delay_sec = 0.04 },
]
```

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

Multi-bone appendage and soft-tissue chains (`@role:aux.genital_chain`, `@role:aux.tail_chain`, `@role:aux.chest_l/r`, `@role:aux.glute_l/r`) combine second-order `[[spring_bones]]` dynamics with XPBD distance/bending projection against actor torso, pelvis, and thigh capsules/ellipsoids so chains never clip through thighs or the pelvis during deep crouches or paired poses:

```toml
[[spring_bones]]
id = "chest_left_soft"
bone = "@role:aux.chest_l"
target_role = "receiver"
freq_hz = 4.2
damping = 0.52
max_offset_mm = 18.0
max_rot_deg = 12.0
soft_clamp = true
adaptive_damping = true
coupled_with = "@role:aux.chest_r"
coupling_strength = 0.35
```

- Always set `target_role` on role-specific springs and `[[contact_drivers]]` so multi-actor scenes never bleed one actor's secondary motion onto another.
- Use `soft_clamp = true` for smooth asymptotic `tanh` compression near `max_offset_mm`, and `adaptive_damping = true` to suppress high-frequency chatter during fast transitions.
- Leave `squash_strength = 0.0` (default) on facial/orifice bones to uphold the unity-scale invariant (`local_scale: None`).

---

## 5. Baking `.bsdf` Local SDFs & Tier 1 Rigs in Blender (`backlot_body_kit.py`)

Use **`tools/blender/backlot_body_kit.py`** (both a Blender 4.x/5.3+ N-Panel add-on and a pure-Python headless CLI) to build, skin, and bake custom body packs:

1. **Install in Blender:** `Edit -> Preferences -> Add-ons -> Install from Disk...` -> `tools/blender/backlot_body_kit.py`, then open **View3D -> Sidebar (`N`) -> Backlot Body Kit**.
2. **1-Click Operators:**
   - **Build Tier 1 Rig (`backlot.build_tier1_rig`):** Spawns the canonical `rage9_biped_v1` skeleton plus standardized Tier 1 facial and pelvic/chest/glute/chain helper bones.
   - **Build Tier 1 Test Mannequin (`backlot.build_tier1_mannequin`):** Generates a smooth test mannequin (`dual`, `receiver`, or `initiator` variant) with recessed oral and pelvic corridors for rapid solver QA.
   - **Bind Tier 1 Weights (`backlot.bind_tier1_weights`):** Transfers smooth C2 Wendland capsule-falloff skinning weights strictly normalized to RAGE's **4-bone/vertex limit** (`sum(w) == 1.0`, zero unweighted vertices).
   - **Export Tier 1 Body Pack (`backlot.export_tier1_body_pack`):** Auto-measures directional `metrics_mm`, bakes binary `4,136`-byte `.bsdf` v1 grids (`sdfs/head_oral.bsdf`, `sdfs/pelvis_corridor.bsdf`) with FNV-1a-64 checksums, and writes a lint-clean `body_profile.toml`.
3. **Headless CLI Mode:**
   ```bash
   python3 tools/blender/backlot_body_kit.py --build-test-pack /tmp/tier1_body_pack --variant dual
   cargo run -p backlot-cli -- lint /tmp/tier1_body_pack/body_profile.toml --format json
   ```

---

## 6. Graceful Tier 0 -> Tier 1 -> Tier 2 Degradation

Every framework pack works across vanilla RAGE peds, partially rigged custom bodies, and full Tier 1 anatomical rigs without separate scene branches:

| Tier | Rig Capabilities Present | Runtime Behavior |
| :--- | :--- | :--- |
| **Tier 0 (Vanilla / Base)** | Standard RAGE biped skeleton only (no custom `@role:aux.*` bones). | Corridor alignment, elliptical pre-entry funnel, keep-out hyperplane, whole-body IK, and CoM balance run at full fidelity; Tier 1 aux bindings gracefully no-op while Tier 2 GPU `DeformFieldPod` supplies smooth vertex-level stretch, bulge, indent, and drag. |
| **Tier 1 (Auxiliary Helper Rig)** | Skeleton provides `@role:aux.*` ring/spreader/chain bones (or facial `sub1` bones). | `AnatomicalSoftTissueSolver` drives multi-bone parting, hinging, viscoelastic creep/rebound, and XPBD chain collision; Tier 2 GPU primitives automatically attenuate (`DEFORM_FLAG_MICRO_SURFACE_ONLY`) to micro-surface detail so Tier 1 + Tier 2 never double-deform. |
| **Tier 2 (GPU Vertex Deform)** | Exact 64-byte `DeformFieldPod` (`backlot_tier2_deform.hlsl`, DXIL/SPIR-V) with `DEFORM_FLAG_ANISOTROPIC_ELLIPSE` (`1 << 2`). | Bit-matched CPU/GPU `RadialStretch` (`aux_vec = [inner_radius_m, rx_ratio, rz_ratio]`), `CorridorBulge`, `SurfaceIndent`, and `SurfaceDrag` deform the live mesh smoothly at 60–120 Hz. |

---

## 7. Validation & Conformance Checklist

Before publishing a custom body or framework pack:

1. **Lint `body_profile.toml` and `manifest.toml`:**
   ```bash
   cargo run -p backlot-cli -- lint packs/<your.pack>/body_profile.toml --format json
   cargo run -p backlot-cli -- lint packs/<your.pack>/manifest.toml --format json
   ```
2. **Audit across body-size stress matrix (`5'0" Skinny` to `6'5" Heavy`):**
   ```bash
   cargo run -p backlot-cli -- audit packs/<your.pack> --matrix fast --render-sheet /tmp/audit_sheets --format json
   ```
3. **Verify in 3D Live Studio or Live Game (`[F9]`):** Preview corridor splines, keep-out planes, elliptical openings, and `GarmentRefitMode` compression via `backlot-cli studio` (`127.0.0.1:7878`) or the in-game `[F9]` Body Calibrator.

---

## 8. VS3 Live `fiDevice` VFS, NPC Surface Inspection & Zero-Graft Native Mode

Backlot **VS3** (`crates/backlot-vfs`, `crates/backlot-stage::npc_graft`) preserves every NPC's native head, hair, face, voice, and outer wardrobe while dynamically equipping or binding modular anatomical corridors:

1. **Zero-Alloc `BacklotFiDevice` & Lazy Tree-Preserving `.ymt` Patching:**
   - Mounted `.ydd`/`.yft`/`.ytd` RSC7 overrides (`parse_rsc7_header`) are preloaded on mount into immutable `Arc<[u8]>` buffers so RAGE `pgStreamer` `read_bulk` calls perform **zero** file opens or heap allocations.
   - `[[meta_patches]]` targeting unmounted vanilla files (such as `common:/data/metapeds.ymt`) are stored as `PendingMetaPatchRule` entries and composed lazily at `BacklotFiDevice::open_with_base` via `patch_rage_xml_preserving_tree`, preserving attributes, comments, and nested `<Item>` subtrees without shadowing base game files.
2. **Dynamic Nearby NPC Surface Inspection (`inspect_npc_surface_from_staged_mesh`):**
   - Inspects CPU-staged `bodies_lower` / `bodies_upper` vertices captured at `fiDevice`/`RSC7` stream-in (never loose `lowr` trousers or synchronous DX12 VRAM readbacks) in `SKEL_Pelvis`-local coordinates alongside `crSkeleton` `sub1` mouth landmarks in `SKEL_Head`-local space.
   - Extracts `pelvis_anterior_m`, `pelvis_posterior_m`, `pelvis_half_width_m`, `perineal_z_offset_m`, `proportion_scale`, and `oral_mouth_center_head_local`.
3. **Skin-Matched Modular `.ydd` Grafting vs. GTA VI Zero-Graft Binding (`plan_npc_modular_graft`):**
   - For unmodified RDR2 NPCs lacking interior corridors, attaches `ModularGraftComponentSpec` modules inheriting `PedNativeSkinShaderBinding` (`palette_hash`, `tint0..2`, `albedo_tex_hash`, `normal_tex_hash`, `material_tex_hash`, `wetness_norm`) directly from the ped's live shader state.
   - When `native_corridor_vertex_count >= NATIVE_MODELED_CORRIDOR_MIN_VERTICES` (12) — e.g. GTA VI RAGE 9 native modeled bodies — or when a Tier 1 custom body is already bound, automatically returns `ModularGraftDecision::ZeroGraftNativeBind` so VS2 GPU deformers and corridors bind directly onto native vertices.