# Backlot Corridor, 6-DoF IK, Staging & Prop Architecture Review

> **Status:** Architectural Audit & Refactor Plan (2026-12-06, based on live `RDR2.exe` Story Mode captures `tonic_closeup_v2`, `tonic_closeup_v3`, `tonic_side_v3`, and `pelvis_side_v2`).
>
> **Purpose:** Root-cause analysis of recurring arm twisting/glitching, mouth/corridor misalignment, prop-grip drift, and pelvic staging fragility — plus a clean, scalable target architecture for all future oral, vaginal, anal, hand, and prop penetration scenes across arbitrary actor heights, body shapes, and postures.

---

## Executive Summary

Backlot’s current runtime alignment pipeline is **inverse-kinematic feedback patching on top of uncalibrated root staging**. Every recurring defect observed live on `F11` (`tonic-care`) and `F5` (`corridor-qa`) traces back to **four coupled structural issues**, not per-scene tuning:

1. **Over-constrained `Full6DoF` + sibling `RB_*_ForeArmRoll` illusion + non-smooth Barzilai-Borwein secant loop** inside `apply_live_six_dof_effectors` (`crates/backlot-native/src/cr_skeleton.rs`).
2. **Closed-loop state poisoning**: `capture_snapshot` reads RAGE’s **post-IK, post-additive** `m_ObjectTransforms` from Frame `N-1`, and `emit_node_corridors` treats them as the base animation pose on Frame `N` — forcing 6 stacked anti-latch/smoothing hacks that guarantee lag and drift.
3. **Prop & grasp split-brain**: dual-authored mock offsets in `manifest.toml`, hardcoded `calibrated_hand = None` in `runner.rs`, and a Z-only `palm_seat_shift` re-attach band-aid instead of one calibrated `PH_{L,R}_Hand` source of truth.
4. **Root-distance staging (`pair_separation_m + torso_pad`) instead of contact-space staging**, fighting a rigid broad-phase capsule audit (`check_actor_pair_penetrations`).

---

## 1. Exact Root-Cause Diagnosis

### A. Why the Right Arm Glitched & Twisted in Live `F11` (`tonic_closeup_v3` / `tonic_side_v3`)

Live telemetry from `tonic_closeup_v3/game_qa_report.json`:
- `SKEL_R_Forearm` (`bone_index=281`, `parent=280`): axial X-twist = **`15.00°`** — hard-pinned to `SIX_DOF_MAX_ELBOW_HINGE_TWIST_DEG = 15.0` (`crates/backlot-native/src/cr_skeleton.rs:2887, 3538`).
- `SKEL_R_Hand` (`bone_index=282`, `parent=281`): axial X-twist = **`105.00°`** — hard-pinned to `SIX_DOF_MAX_AXIAL_PRONATION_DEG = 105.0` (`cr_skeleton.rs:2891, 3605`), setting `wrist_was_clamped = true` (`3610`).

The exact chain of bugs:
1. **`Full6DoF` forced on radially symmetric probes (`crates/backlot-stage/src/runner.rs:8972, 9081`):**
   - A bottle neck (and any cylindrical/anatomical penetration probe) only needs its **insertion axis (`+Y`)** aligned; roll around `+Y` is a free degree of freedom.
   - `cr_skeleton.rs:3209–3217` already supports `AlignNormal` (`align_mode == 1`), but `emit_node_corridors` hardcodes `Full6DoF`, locking an arbitrary non-ergonomic wrist roll onto `SKEL_R_Hand`.
2. **The `RB_R_ForeArmRoll` sibling-hierarchy trap (`cr_skeleton.rs:3530–3658`):**
   - In RAGE, `RB_R_ForeArmRoll` is a **sibling leaf child** of `SKEL_R_Forearm`, **not** a parent of `SKEL_R_Hand` (`SKEL_R_Hand.parent = SKEL_R_Forearm`).
   - Stripping `SKEL_R_Forearm` axial twist to `<= 15°` dumps 100% of `(required_pronation - 15°)` onto `SKEL_R_Hand`. Writing `0.55 * twist` onto `RB_R_ForeArmRoll` twists mid-forearm skin visually, but gives **zero kinematic relief** to `SKEL_R_Hand` — guaranteeing it hits the `105°` clamp and sets `wrist_was_clamped = true`.
3. **Barzilai-Borwein secant instability (`cr_skeleton.rs:3324–3702`):**
   - Translating the wrist cannot solve a fixed-world `Full6DoF` axial pronation clamp (`105°`).
   - Running an 8-iteration finite-difference secant loop (`gain in [0.45, 6.0]`, `3687`) across piecewise non-smooth clamps — dual elbow-up guards (`max_z = 0.6` at `3401` vs `0.82` at `3437`), swing-only `wrist_relief_swivel_rad` (`2921–2985`) with a `120°..170°` fade-to-zero discontinuity (`2982`), and frozen clavicle/spine3 (`3317`) — causes consecutive frames to jump between branches -> **visible arm/elbow glitching and popping**.

### B. Closed-Loop State Poisoning (`capture_snapshot` -> `runner.rs` -> `cr_skeleton_hook.rs`)

- `capture_snapshot` (`crates/backlot-native/src/lib.rs:7218`, `cr_skeleton_hook.rs:1177–1205`) reads `m_ObjectTransforms` **after** Stage-2 overrides, self-collision, and 6-DoF IK have already mutated them in-place (`cr_skeleton_hook.rs:1717–1770`).
- Because `runner.rs` never sees the **pre-IK base animation pose**, it accumulated 6 fragile compensation hacks:
  1. `pos_w.min(0.92)` (`runner.rs:8953–8957`) — deliberate 8% tracking error every frame so IK doesn't latch forever on withdrawal.
  2. `axial_reach_assist_m` + `last_applied_axial_assist_m` (`runner.rs:8261–8340`) — 1D axial subtraction blind to radial IK, lever-arm rotation, and pelvis offsets.
  3. `radial_misaligned_w` deadzone (`runner.rs:8813`) — drops `contact_capture_w` to `0%` below `35 mm` radial error (`6.8%` at `42 mm`), causing `35–42 mm` pre-entry/blend-in dips (`v3` samples 0–3: `-35..-40.5 mm`).
  4. `prev_wb.inverse()` / `prev_applied_w.inverse()` (`runner.rs:9111–9119, 9282–9294`) — non-commutative world-space subtraction of stale parent/child rotations.
  5. Cascaded `< 1.0` filters (`xpbd_k` + `cavity_u` + `funnel_w` + `eff_w_smooth` + `smoothed_target_*` + `pos_w <= 0.92` + `lerp` in `cr_skeleton.rs:3342`).
  6. `corridor.rs:2489–2525` attenuating rigid IK radial targets with soft-tissue `xpbd_k` compliance.

### C. Prop & Grasp Split-Brain (`manifest.toml`, `grasp.rs`, `runner.rs`, `lib.rs`)

- `tonic-care/manifest.toml` dual-authors `prop_attach` and `sockets.tonic_vial_tip` in `SKEL_R_Hand` space against a 22 mm mock cylinder while live `p_bottlemedicine01x` is `68 × 66 × 218 mm` (`pivot = [0, 0.001, 0.109]`) attached to `PH_R_Hand`.
- `runner.rs:7922` hardcodes `calibrated_hand = None` when calling `synthesize_grasp_calibrated`, solving fingers against canonical `DIGIT_SPECS` instead of the ped’s real `CachedLiveSkeleton` hand geometry.
- `palm_seat_shift` (`grasp.rs:995–1021`) only pushes along `-Z`, never aligns X/Y palm centering (`prop_axis_to_ph_hand_mm = 48.12 mm`, `prop_grip_to_ph_hand_error_mm = 14.12 mm` in `v3`), and `grasp_out.prop_tip_offset/rot` is skipped whenever `source_offset_local != 0`.

### D. Root-Distance Staging vs. Broad-Phase Capsule Audit (`corridor-qa`, `F5`)

- `runner.rs:2835, 2966, 9953` stages pairs via `pair_separation_m + compute_pair_torso_separation_delta_m(...)` (`chest_depth_mm.max(belly_depth_mm)`). Chest depth has no geometric relationship to pelvic corridor entry (`pelvis.corridor_entry`), chain reach (`0.247 m`), posture, or height delta.
- Broad-phase `check_actor_pair_penetrations` (`body_proxy.rs:1935–1951`, `audit.rs:568–600`) only excuses `(pelvis, pelvis)` and flags thigh capsules at `> 15 mm`, trapping standing pelvic scenes on a knife-edge between air gap (`0.62 m`) and thigh overlap (`0.28 m`).

---

## 2. What Should Be DELETED / Replaced

| Heuristic / Component | Exact Location | Action |
| :--- | :--- | :--- |
| 8-iter Barzilai-Borwein secant lever-arm loop | `crates/backlot-native/src/cr_skeleton.rs:3324, 3659–3698` | **Delete.** Replace with `AlignNormal` free-roll orientation + single analytic 2-bone solve (+ 1 damped correction if swing saturates). |
| `RB_*_ForeArmRoll` `15°` elbow unroll dump | `crates/backlot-native/src/cr_skeleton.rs:2887, 3530–3555` | **Delete.** Split forearm pronation kinematically `Forearm (~60%) + Hand (~40%)` relative to rest pose; drive `RB_*_ForeArmRoll` purely as a passive visual skin follower. |
| Dual elbow guards (`0.6` vs `0.82`) + discontinuous `wrist_relief_swivel_rad` | `crates/backlot-native/src/cr_skeleton.rs:2855–2985, 3401, 3437` | **Replace** with one continuous swivel objective minimizing `wrist_swing_excess² + wrist_pronation_excess² + elbow_height_penalty` seeded from previous tick. |
| Hardcoded `Full6DoF` on radial probes | `crates/backlot-stage/src/runner.rs:8972, 9081` | **Replace** with `AlignNormal` default for symmetric probes (`cylinder_wrap`, `chain`, oral/vaginal/anal/tongue); opt-in `Full6DoF` for directional grips. |
| All 6 post-IK feedback band-aids (`axial_reach_assist_m`, `pos_w.min(0.92)`, `r > 35 mm` deadzone, `prev_wb/prev_applied.inverse()`, stacked lag filters) | `crates/backlot-stage/src/runner.rs:8261–8340, 8813–8962, 9111–9119, 9282–9294` | **Delete** once Pre-IK base poses are captured cleanly in `cr_skeleton_hook.rs`. |
| `xpbd_k` / `cavity_u` softening of rigid IK radial target | `crates/backlot-stage/src/corridor.rs:2489–2525` | **Split.** Keep IK target exact on corridor centerline; keep XPBD/strain/compliance strictly in soft-tissue/morph/foley/recoil physics. |
| Z-only `palm_seat_shift` + dual mock offsets | `crates/backlot-stage/src/grasp.rs:995–1021`, `runner.rs:7956–7993` | **Replace** with single-source `CalibratedHandGeometry` + `PropGeometry` placement in `PH_{L,R}_Hand` space. |
| `pair_separation_m + torso_pad` staging | `crates/backlot-stage/src/runner.rs:2835, 2966, 9953`, `ik.rs:369–388` | **Replace** with contact-space staging derived from the node’s primary `contact_anchor`. |

---

## 3. Scalable Target Architecture (Oral, Vaginal, Anal, Hand & Prop)

### A. Pre-IK Base-Pose Snapshot (Breaks the Feedback Loop Forever)
- In `cr_frame_fast_pose_detour_entry` (`crates/backlot-native/src/cr_skeleton_hook.rs:1732`), immediately **after** `orig(skel, frame_data, accel)` (pure base animation + Stage-1 `.bclip`) and **before** Stage-2 overrides / self-collision / 6-DoF IK mutate `m_ObjectTransforms`, copy the ~68 canonical bone transforms into a lock-free double-buffered per-actor slot (`~1.5 KB` memcpy, zero alloc, zero locks).
- Keep cooperative aim (`coop_aim`), pelvis offsets, and IK strictly in Stage 2 so `orig(skel)` is always 100% pure base pose.
- Expose `WorldSnapshot::pre_ik_bones_for(actor)` to `SceneRunner`.
- **Payoff:** Corridor alignment sees the true animated intent every tick (`position_weight = 1.0` at contact, exact withdrawal release with zero latching, zero `0.92` cap, zero `axial_reach_assist_m`, zero `prev_applied_w.inverse()`).

### B. Clean Corridor-to-IK Separation (Geometry vs. Soft-Tissue Physics)
- Split `corridor.rs` output into:
  1. **`KinematicsTarget` (exact geometry):** Inside capture, exact centerline point `C(depth_clamped)` (with bounded radial play only if `r_probe < r_corridor` is requested) and tangent `T(depth_clamped)`. Pre-entry (`depth < 0`), a smooth $C^1$ Bezier/Hermite lead-in from the pre-IK clip tip to `(C(0), T(0))` with zero `35 mm` deadzone.
  2. **`TissuePhysicsState` (soft tissue & feedback):** All XPBD wall strain, `cavity_u`, Lugre friction, facial jaw/lips, `DeformFieldPod`, `MORPH_CHANNELS`, spring recoil, and haptics/foley.
- Use **`AlignNormal`** by default for radial/cylindrical probes (bottles, fingers, tongue, pelvic chains), letting the wrist choose its **free axial roll around the insertion axis** to stay comfortably centered inside physiological limits (`0` clamps, `0` secant pops).

### C. Unified Continuous 4-Joint Arm IK (`cr_skeleton.rs`)
- For `AlignNormal` + `source_offset_local`: compute minimal-swing hand orientation aligning socket `+Y` -> corridor `+Y` while choosing the free roll angle around `+Y` to minimize wrist deviation -> compute exact `wrist_target = target_tip - q_end * src_off`.
- Optimize elbow swivel continuously over `[-pi, pi]` (seeded from prior tick to guarantee temporal continuity) minimizing `wrist_swing_excess² + wrist_pronation_excess² + 0.1 * elbow_above_shoulder²`.
- Distribute pronation kinematically `Forearm (60%) + Hand (40%)` relative to rest pose; update `RB_*_ForeArmRoll` strictly as a visual skin follower.

### D. Contact-Space Staging & Posture Adaptation (All Heights & Postures)
- **Pelvic / Head-to-Body Corridors:** Solve `(X, Y, Yaw)` in `init_stage2_warp` so base-clip probe entry aligns with `corridor_entry` at midpoint stroke depth (using actual `pelvis.corridor_entry` / `face.mouth_center` heights and slopes). Leave `SetPelvisOffset` (`<= ±5 cm`) for dynamic compliance only.
- **Limb / Prop Reach Corridors:** Place roots at the closest torso-clear distance (`>= 20 mm` capsule clearance) where `shoulder -> corridor_entry` sits inside `[0.55, 0.85] * arm_reach`.
- **Height Mismatch Solver:** When vertical delta between partner contact heights exceeds comfortable spine pitch (`> 12°`), distribute height delta automatically across knee/crouch flex (`Level-0` foot-locked pelvis drop) + cooperative spine/neck pitch at node entry.

### E. Single-Source Prop & Calibrated Hand Pipeline
- Populate `CalibratedHandGeometry` from `CachedLiveSkeleton` (`PH_{L,R}_Hand` + live finger rest poses) and pass it into `synthesize_grasp_calibrated` (never `None`).
- Author props once via geometric metadata (`principal_axis`, `grip_station_fraction`, `tip_station_m`, `grasp_archetype`), letting `compute_palm_seated_prop_pose` emit **both**:
  1. Exact `AttachProp` pose in `PH_{L,R}_Hand` on the first attach (no `PROP_REATTACH` flicker), and
  2. Exact derived IK tip `(source_offset_local, source_rot_local)` in `SKEL_{L,R}_Hand` via `canonical_socket_pose_in_parent`.

---

## 4. Phased Refactor Plan

### Phase 1 — Stabilize `F11` & `F5` Immediately (Highest ROI)
1. **Fix `cr_skeleton.rs` & `runner.rs` align mode:**
   - Default corridor radial probes to `AlignNormal` with free axial roll optimization.
   - Remove the `15°` `SKEL_Forearm` unroll dump (restore kinematic `60/40` forearm/hand pronation sharing + passive `RB_*_ForeArmRoll` skin follower) and delete the 8-iter BB secant loop + `120°..170°` swivel discontinuity.
2. **Add Pre-IK Base-Pose Capture (`cr_skeleton_hook.rs` -> `WorldSnapshot`):**
   - Snapshot pre-IK canonical transforms right after `orig(skel)` before Stage-2 overrides/IK mutate `m_ObjectTransforms`.
   - Delete `pos_w.min(0.92)`, `axial_reach_assist_m`, `r > 35 mm` radial deadzone, `prev_applied_w.inverse()`, and `xpbd_k` attenuation of the IK radial target.
3. **Wire `CalibratedHandGeometry` + single-source prop tip (`runner.rs`, `grasp.rs`, `tonic-care/manifest.toml`):**
   - Pass live calibrated hand geometry into `synthesize_grasp_calibrated` and derive `tonic_vial_tip` directly from measured `PropGeometry` + `PH_R_Hand`.

### Phase 2 — Generalize Across All Oral, Vaginal, Anal & Hand Corridors
1. Replace `pair_separation_m + torso_pad` with contact-space staging + height-delta crouch/spine distribution.
2. Add contact-aware thigh/hip abduction clearance for close pelvic corridors (`body_proxy.rs`, `audit.rs`, `corridor-qa`).
3. Extend `AlignNormal` vs `Full6DoF` + curved Hermite waypoint tangent tracking cleanly to `apply_live_axial_effectors` (head/neck/pelvis/spine corridors).

### Phase 3 — First-Try Pack QA & Authoring Guardrails
1. Enforce prop asset contracts in `backlot-cli audit` (flag mock-vs-live radius mismatch `> 5 mm` or `prop_axis_to_ph_hand_mm > 15 mm`).
2. Upgrade `backlot-cli qa evaluate-live-report` to gate on **mean / p95 / max** `prop_tip_to_mouth_error_mm` across all contact samples (not just the single best sample) and report `wrist_clamped_frames`, `elbow_twist_deg`, and `pre_ik_vs_post_ik_err_mm`.
3. Validate contact-anchor geometry and canonical rig calibration directly inside `backlot-cli import-motion` before launching `RDR2.exe`.

---

## 5. Audit Verification, Corrections & Implementation Status

### Verification Against Codebase & `.cache/qa/tonic_closeup_v7`
All four root-cause chains diagnosed in Sections **1.A–1.D** were confirmed against the codebase and live `.cache/qa/tonic_closeup_v7` telemetry:
- **1.A (`Full6DoF` / `RB_*_ForeArmRoll` / BB secant):** Radial probes were locked to `Full6DoF`, `SKEL_R_Forearm` was capped at `15°` while `RB_R_ForeArmRoll` received a visual-only sibling twist, and the 8-iteration Barzilai-Borwein secant loop crossed discontinuous wrist/elbow clamps.
- **1.B (Post-IK closed-loop poisoning):** `capture_snapshot` read mutated post-IK `m_ObjectTransforms`, forcing `pos_w.min(0.92)`, `axial_reach_assist_m`, the `35 mm` radial deadzone, and inverse-quaternion feedback hacks.
- **1.C (Prop/grasp split-brain):** `tonic-care` dual-authored `prop_attach` and `sockets.tonic_vial_tip` against a `22 mm` mock radius while `runner.rs` passed `calibrated_hand = None`.
- **1.D (Root-distance staging):** `pair_separation_m + torso_pad` ignored `contact_anchor` geometry and fought rigid broad-phase thigh capsule checks.

### Architectural Corrections Applied During Implementation
1. **Strict `TIERS` T0 Placement:** Placed shared contract types (`EffectorAlignMode`, `CalibratedHandGeometry`, `WorldSnapshot::pre_ik_bones_for`, `is_closed_loop_procedural_clip_hash`) in `backlot-bridge` (Tier 0) to preserve the acyclic dependency graph enforced by `workspace_layers.rs` (`backlot-native` and `backlot-stage` remain T2 siblings).
2. **Live RAGE `RB_*_ForeArmRoll` Hierarchy & `mid_neutral_local_rot`:** Modeled the actual RDR2 bone parent chain (`344 -> 343 SCALE_R_Forearm -> 281 SKEL_R_Forearm`), splitting pronation kinematically without double-counting twist and preserving `mid_neutral_local_rot` as a passive visual skin follower.
3. **Stage-1 / Stage-2 Pass Split & Lock-Free `PreIkActorPoseTable`:** Separated Stage-1 `PostAnimPreSkinning` base-pose + `.bclip` evaluation from Stage-2 `PostBasePoseProcedural` IK/overrides, capturing pure pre-IK transforms into a 16-slot lock-free seqlock `PreIkActorPoseTable` on the hook hot path.
4. **Joint `AlignNormal` Free-Roll $\phi^*$ & Non-Axial Lever-Arm Optimization:** Solved the free axial roll $\phi^*$ around the probe insertion axis analytically together with continuous elbow swivel optimization over non-axial lever-arm error (`0` secant iterations, `0` wrist-clamp discontinuities).

### Additional Bugs Found & Fixed During Rollout
1. **`apply_live_axial_effectors` `AlignNormal` `src_rot_loc` & Non-Pelvis Aim Blend:** Fixed `src_rot_loc` handling in `AlignNormal` mode and non-pelvis aim blending inside `apply_live_axial_effectors`.
2. **Pass-1 `SKEL_Pelvis` Axial Ordering & `SetPelvisOffset` Dedup:** Executed Pass-1 `SKEL_Pelvis` axial adjustments prior to Pass-2 foot-lock pins and deduplicated redundant `SetPelvisOffset` emissions.
3. **Curved Hermite `KinematicsTarget` Tangent Tracking & Deadzone Removal:** Enabled curved Hermite waypoint tangent tracking in `KinematicsTarget` and removed the `5°` interior orientation deadzone.
4. **Statistical Multi-Sample QA Gating (`game_visual_qa.ps1` / `qa_cli.rs`):** Replaced single-best-sample cherry-picking with contact-filtered `mean` (`< 15.0 mm`), `p95` (`< 20.0 mm`), and `max` (`< 25.0 mm`) gating, plus `wrist_clamped_frames` (`E1209`), `max_elbow_twist_deg` (`E1210`), and `pre_ik_vs_post_ik_err_mm` (`I1211`) telemetry, alongside offline `backlot-cli audit` prop contract checks (`E1008`) and `backlot-cli import-motion --validate-manifest / --rig-calibration` validation.

### Current Verification Status (`AGENTS.md` Section 5)
- **Offline:** `backlot-stage`, `backlot-cli` unit/integration suites, clippy (`-D warnings`), and pack audits (`tonic-care`, `corridor-qa`, `sample-anim-pack`) are green offline.
- **Live `RDR2.exe` Story Mode:** **wired-but-unverified** — all runtime hooks and CLI QA gates are wired, pending a fresh live `game_visual_qa.ps1` + `backlot-cli live cycle` capture committed as dated evidence.

---

## 6. Coupled Multi-Actor Spatial Constraint & Biomechanical Utility Graph (`spatial_graph.rs`)

### Why Isolated Per-Bone Math Fails — And Why Spatial Constraint Graphs Beat Heavy ML on the Script Fiber
Isolated one-way per-bone heuristics (scalar `crouch_deltas` + fixed `16°` bilateral thigh abduction) fail when multiple body heights (`5'0" Skinny` through `6'5" Heavy`), limbs, torso volumes, free hands, and concurrent `Oral` / `Vaginal` / `Anal` corridors interact across `N` actors:
- Lowering one pelvis for a hip corridor shifts upper-spine reach for a concurrent `Oral` anchor, while pitching `SKEL_SPINE0` / `SKEL_SPINE1` moves every downstream hand/head socket simultaneously.
- Fixed thigh abduction swings unpinned standing legs when partners are separated beyond thigh-overlap distance, whereas static finger poses either hover outside or clip into a partner's `Heavy` belly/chest volume.
- Conversely, running heavy neural/ML inference runtimes inside `Backlot.asi` violates real-time script-fiber safety (allocation/latency budgets, nondeterminism across 30–240 Hz framerates, and hard ankle/ROM/anatomy invariants).

### Implemented Architecture (`crates/backlot-stage/src/spatial_graph.rs`)
`solve_multi_actor_spatial_graph` replaces isolated scalar crouch/abduction heuristics in `SceneRunner::emit_node_corridors` with a deterministic, zero-steady-state-alloc N-actor **Coupled Spatial Constraint & Biomechanical Utility Graph**:
1. **Coupled Gauss-Seidel XPBD Relaxation (`solve_coupled_xpbd`):** Simultaneously relaxes `N` actors (`pelvis_delta` transverse XY + strictly downward-only `pelvis_delta.z <= 0` crouch bounded by `RoleSpec::allow_pelvis_compensation` and `max_knee_flex_deg`, `lumbar_tilt_pitch_rad` on `SKEL_SPINE0`, `spine_pitch_assist_rad` on `SKEL_SPINE1` for non-hand upper-body probes, and `bilateral_thigh_abduction_rad` scaled dynamically by partner thigh/pelvis volume and proximity-gated for `Standing | Wall` vs non-standing postures).
2. **Temporal Exponential Smoothing & Stance Slew Clamps (`SpatialGraphSceneState`):** Enforces framerate-invariant EMA filtering (`smoothing_tau_sec`), linear speed clamping (including `< 55 mm/s` horizontal XY step cap within the `85 mm/s` planted foot-skate budget), and angular slew clamping across teleport/target switches, with full reset on scene/node transitions and abort.
3. **Elbow Pole Clearance, Free-Hand Anti-Clip Pushout & 15-Phalanx Wrapping:** Computes torso-cleared elbow swivels (`push_limb_pole_out_of_torso`) and inspects non-corridor hands within `free_hand_touch_band_m` (`0.035 m`). Penetrating hands (`> 2.0 mm`) receive smooth C2 anti-clip `SetTwoBoneIkPin` pushout; touching hands receive 15-phalanx curved finger wrapping (`__backlot_spatial_graph_fingers:clip`, `local_scale: None`) and emit `SurfaceContactIntent` (`DeformFieldPod` skin compression).
4. **Biomechanical Utility Scoring & Corridor Pre-Conditioning:** Outputs per-orifice `OrificeReadinessScores` (`oral_01`, `vaginal_01`, `anal_01`) and `SpatialEdgePrediction` deltas (`predicted_probe_delta_world`, `predicted_orifice_delta_world`, `predicted_orifice_rot_delta`) consumed directly by `emit_node_corridors` before `solve_corridor_contact_tapered`.
5. **1:1 `MockBridge` `pre_ik_bones` Stage-1/Stage-2 Parity (`crates/backlot-bridge/src/{types.rs, mock.rs}`):** `CLIP_SPATIAL_GRAPH` (`__backlot_spatial_graph:clip`) and `CLIP_SPATIAL_GRAPH_FINGERS` (`__backlot_spatial_graph_fingers:clip`) are registered in `is_closed_loop_procedural_clip_hash`, and `MockBridge` filters all closed-loop procedural layers out of `WorldSnapshot::pre_ik_bones` while preserving them in full FK `bones` — eliminating Stage-1/Stage-2 test-vs-live divergence.

### Verification Summary (`spatial_graph.rs`)
- **Offline:** Unit tests in `spatial_graph::tests`, all `355` `backlot-stage` unit tests, `16` `corridor_penetration_physics` integration tests, `2` end-to-end `multi_actor_spatial_graph` integration tests (2-actor build mismatch + `pre_ik_bones` isolation + 3-actor coupled vaginal/oral/free-hand wrap), workspace `clippy -D warnings`, and `tonic-care` / `corridor-qa` fast-matrix audits verify zero ankle lift, clean teardown, and zero foot-skate/ROM violations.
- **Live `RDR2.exe` Story Mode:** Remains **wired-but-unverified** until live in-game QA captures are committed per [`docs/ROADMAP.md`](ROADMAP.md).
