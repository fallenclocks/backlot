# Architecture Decision Record — Backlot V2.1: Universal Custom Anatomy, Living Character Physics & Blender 1:1 WYSIWYG Studio (Epic #18)

**Status:** Locked for Epic #18 Implementation  
**Baseline:** Commit `dbc8ba9` (Epic #17 Complete)  
**Target Rigs:** Engine-Agnostic (`backlot-stage`, `backlot-bridge`, Blender Studio) -> RDR2 (RAGE 8), GTA VI Day-1 (RAGE 9), and Third-Party Custom Skeletons/Body Mods.

---

## 1. Purpose & Architectural Principles

Epic #17 established live bone-frame bijection (`rig_calibration.json`), algorithmic 5-finger grasp synthesis, landmark-anchored corridors, whole-body constrained IK, separated Tier 1 + Tier 2 facial tissue solving, and live `WorldPerceptionSnapshot`.

Epic #18 generalizes those foundations from built-in humanoid defaults to an **open, zero-fork custom-anatomy platform** and closes the remaining runtime, physics, and Blender translation gaps:

1. **Zero-Fork Custom Anatomy & Body-Mod Extensibility:** Third-party body mods (custom pelvic/orifice rigs, curvy/fantasy morphologies, creature appendages) configure `custom_landmarks`, `soft_tissue_profiles`, and standardized `@role:aux.*` chains/rings declaratively in `body_profile.toml` without modifying core engine code.
2. **Anisotropic & Directional Corridor Guidance:** Body cavities and cleavage/entry regions are rarely circular cylinders. Pre-entry funnels, clearance hyperplanes, and viscoelastic entry-yield thresholds handle elliptical cross-sections and anatomical obstructions (nose/chin, pubic symphysis, sacrum).
3. **Graceful Tier 0 -> Tier 1 -> Tier 2 Degradation:** Every soft-tissue region operates smoothly even on vanilla rigs lacking custom helper bones (Tier 2 GPU `DeformFieldPod` + corridor physics) while unlocking richer multi-bone spreading/hinging automatically when Tier 1 `@role:aux.*` bones exist — and **strictly preserves `local_scale: None`** on all animated bone overrides.
4. **1:1 WYSIWYG Blender Translation:** Every `.bclip` authored in Blender (via the calibrated deform rig, layered IK/FK animator control rig, or retargeted Rigify/Mixamo/DAZ/FBX clips) exports using the exact `rig_calibration.json` swing+roll bijection, preserves facial/aux local translations, stamps pelvis rest height for runtime proportion scaling, and validates parity (`< 1 mm` / `< 0.5 deg`) in preflight.

---

## 2. Locked Contracts (Stage 0 -> Wave 1 -> Stage 2)

### 2.1 Universal Custom Landmarks & Auxiliary Orifice/Spreader Roles (`body_profile.rs`)

Standardized helper-bone tokens added alongside existing `@role:aux.*` tokens:
- `AUX_ROLE_PELVIS_RING_TOP` (`"@role:aux.pelvis_ring_top"`)
- `AUX_ROLE_PELVIS_RING_BOT` (`"@role:aux.pelvis_ring_bot"`)
- `AUX_ROLE_PELVIS_RING_L` (`"@role:aux.pelvis_ring_l"`)
- `AUX_ROLE_PELVIS_RING_R` (`"@role:aux.pelvis_ring_r"`)
- `AUX_ROLE_LABIA_L` (`"@role:aux.labia_l"`)
- `AUX_ROLE_LABIA_R` (`"@role:aux.labia_r"`)
- `AUX_ROLE_SPHINCTER_RING` (`"@role:aux.sphincter_ring"`)
- `AUX_ROLE_PERINEUM` (`"@role:aux.perineum"`)

Custom anatomy declarations in `body_profile.toml`:
- `[custom_landmarks.<name>]` (`CustomLandmarkSpec`): `parent_bone`, `offset_local_m`, `forward_local`, `up_local`, optional `default_opening_radii_m: [rx, rz]`.
- `[soft_tissue_profiles.<name>]` (`SoftTissueProfileSpec`): `preset` (`oral | pelvic_vaginal | pelvic_anal | glute_cleft | chest_cleavage | custom`), `entry_radii_m`, `yield_threshold`, `compliance`, `viscoelastic_creep_sec`, `viscoelastic_rebound_sec`, `tier2_bulge_gain`, and explicit `clusters: Vec<SoftTissueClusterBinding>`.
- `linter.rs` replaces the closed 6-landmark allowlist with structural namespace validation (`namespace.identifier`, ASCII alphanumeric/`_`/`.`, max 64 chars) so pack authors freely target custom body-mod landmarks.

### 2.2 Anisotropic Elliptical Pre-Entry Funnel & Keep-Out Clearance (`corridor.rs`, `manifest.rs`)

Optional backwards-compatible fields on `SocketSpec` & `CorridorGeometry`:
- `entry_radius_x_m`, `entry_radius_z_m`: anisotropic elliptical opening half-axes (falling back to isotropic `entry_radius_m` when unset).
- `funnel_depth_m`, `funnel_flare_ratio`: outer capture-cone depth & flare multiplier (`>= 1.0`).
- `keep_out_normal_local`, `keep_out_clearance_m`: unilateral approach hyperplane keeping probes clear of rigid anatomical stops (nose/chin, pubis, sacrum).
- `entry_yield_threshold`: normalized contact force/depth threshold gating surface brush deflection vs. smooth cavity opening.

### 2.3 Generalized Soft-Tissue Solver & 64-Byte Elliptical `DeformFieldPod` (`soft_tissue.rs`, `deform_field.rs`, `backlot_tier2_deform.hlsl`)

- `AnatomicalSoftTissueSolver` maintains per-actor/region viscoelastic creep & rebound state and dispatches either built-in anatomical presets (`oral`, `pelvic_vaginal`, `pelvic_anal`, `glute_cleft`, `chest_cleavage`) or custom `[soft_tissue_profiles.<name>]` cluster bindings.
- **Exact 64-byte GPU ABI preservation:** `DeformFieldPod` adds `DEFORM_FLAG_ANISOTROPIC_ELLIPSE = 1 << 2` using `aux_vec = [inner_radius_m, rx_ratio, rz_ratio]` on `RadialStretch` (`kind = 4`), bit-matched between `deform_field::evaluate_single_primitive` (CPU) and `backlot_tier2_deform.hlsl` (DXIL / SPIR-V).
- **XPBD Soft-Tissue Chain Projection (`spring_bones.rs`):** Multi-bone chains solve coupled distance/bending XPBD constraints and project segments outside actor torso/pelvis/thigh capsule/ellipsoid volumes.

### 2.4 Multi-Part Contact Synthesis, CoM Balance & Living Micro-Life (`contact_synth.rs`, `ik.rs`, `inertialize.rs`, `affordance.rs`, `runner.rs`)

- `ContactArchetype` (`hand_body_wrap`, `limb_capsule_wrap`, `surface_press`, `surface_slide`, `orifice_seal`) unifies:
  - 15-phalanx `hand_body_wrap` (via `subtle_contact::solve_five_finger_surface_wrap_into`),
  - full-limb `limb_capsule_wrap` around curved partner torso/hip/limb capsules,
  - `surface_press` / `surface_slide` emitting LuGre drag + Tier 2 `SurfaceIndent` / `SurfaceDrag` primitives.
- `ik.rs::solve_prioritized_whole_body_ik` adds Priority 2.5 Center-of-Mass support-polygon projection (`<= 0.08 m` smooth pelvis bias inside grounded feet/knees/pelvis hull) and continuous null-space self/partner ellipsoid collision repulsion.
- `inertialize.rs` adds an angular-velocity / dead-blend discontinuity guard on `> 90 deg` crossfade/loop jumps (`<= 10.0 rad/s` default cap) preventing ROM velocity spikes.
- `bclip.rs` stores `source_pelvis_height_mm: u16` inside `BclipHeader::reserved` (`0` = legacy `1.0x` fallback), allowing proportion-preserving `SKEL_Pelvis` translation scaling (`0.65x..=1.45x`) across tall and short peds with 100% wire compatibility.
- `runner.rs` activates `micro_life` (`GazeArbiter`, `AffectState`, `FullChainBreathingState`) yielding cleanly to authored leases/tracks, plus `affordance::resolve_perceived_affordance_staging` against `WorldPerceptionSnapshot::affordances`.

### 2.5 Blender 1:1 WYSIWYG Studio Contract (`tools/blender/`)

1. **Exact Swing+Roll Calibration Bijection:** Sample pose deltas using calibrated `retarget_obj_rot * inv(rest_obj_rot)` from `rig_calibration.json` rather than swing-only geometric approximation.
2. **Facial & Aux Local Translation Preservation:** Export translations alongside rotations for `FB_*`/`FACIAL_*`/`FACE_*` and custom `AUX_*` bones (core humanoid limbs remain rotations-only).
3. **Pelvis Height & Loop/Parity Preflight:** Write `source_pelvis_height_mm` into `.bclip` header `reserved`, validate loop seams on looping clips, and enforce `validate_export_against_calibration()` (`< 1 mm` / `< 0.5 deg`) in preflight/export.
4. **Animator Studio Tooling:** 1-click Live Calibration Pull (IPC 7879), layered IK/FK Animator Control Rig (`CTRL_*` over calibrated 62-bone deform rig), upgraded 1-click External Rig Retarget & Bake, interactive 3D Viewport corridor/waypoint/keep-out/landmark gizmos, and 1-click Live Push & Hot-Reload.
