# Epic #34 Phase 3 & Phase 4 — Live Retail `RDR2.exe` Verification Evidence (`2026-12-08`)

- **Branches:** `feat/epic34-phase3-body-contract-schema-v2` (`37b17e1`) -> `feat/epic34-phase4-cleanup-and-evidence`
- **Build / Runtime:** `RDR2.exe` Story Mode (retail Steam testbed, `direct_rage`, `single_player_safe=true`), zero-restart `BacklotCore.dll` hot-reload `Gen 13 -> Gen 21` (`0` crashes, `0` SEH faults, `0` error logs)
- **Scene Verified Live:** `backlot.poc.tonic-care:tonic_care_feed` (`schema_version = 2`, `initiator=66818` Arthur Morgan with shorter female partner Molly O'Shea & tall male partner Kieran Duffy)
- **Strict Live Gate Verdict (`Gen 21`):** **`10/10` Epic #17 gates PASS (`--strict`)** — `backlot-cli qa evaluate-live-report --scenario tonic-care --strict`

## What Shipped in Phase 3 & Phase 4

### Phase 3 — Body Contract, `.bsdf` Corridors, `schema_version = 2` & Principled Live Alignment (`37b17e1`)
1. **Pillar 3.1 (C-ABI `v0.12` Dead Paths Wired):** Wired `AppearanceSurfaceDesc::sockets`, body scalars (`breast_volume`, `muscle_mass`, `body_fat`, `garment_support`, `age_norm`), and `PreIkAlignmentHint::contact_overrides` into `body_profile.rs` and `runner.rs` without bumping C-ABI `v0.12`.
2. **Pillar 3.2 (Real `.bsdf` Corridors):** Connected `.bsdf` signed distance grids to corridor centerline auto-derivation, radial clearance bounds, strain evaluation, and wall push-in (`corridor.rs`, `local_sdf.rs`).
3. **Pillar 3.3 (`schema_version = 2` Showcase Migration):** Added per-role `[postures.<role>]` (including `anchor_slot` & `surface_offset_m`) and high-level semantic `[contacts]`; migrated all `6/6` showcase packs (`6/6` `backlot-cli lint` OK, `7/7` fast audit matrix PASS, `templates/sample-anim-pack` preserved untouched).
4. **Pillar 3.4 (Authored Grips First):** Preserved artist-authored finger tracks in `.bclip` with minimal (`<= 15°`) local-SDF penetration clamping and automatic curl synthesis fallback when finger tracks are omitted (`grasp.rs`).
5. **Pillar 3.5 (Verbose Multi-Penetration Integration Suite):** Added `crates/backlot-stage/tests/epic34_phase3_body_contract_and_penetration.rs` (`5/5` PASS covering oral, vaginal, anal, 3-actor double penetration, and asymmetric seated/standing staging).
6. **Principled Live Mouth-to-Bottle Alignment Fixes (Zero One-Off Hacks):**
   - Multi-spine live clavicle bridge (`SKEL_Spine1..3` + `clav_spine_bridge_rot` across RDR2's `SKEL_Spine4..6`) and asymmetric palm-down hand pronation/supination bounds (`island_solver.rs`).
   - Translation-, posture-, forearm-, and hunch-invariant `fragCacheEntry` ragdoll body-volume depth calibration (`ragdoll_bounds.rs`), eliminating `360–400 mm` phantom chest/belly depth inflation on slim NPCs.
   - Open-loop overreach continuity (`spine1_anchor_pos` + `prev_spine_locals`, `Spine2`/`Spine3`-only overreach leaving `L/RClavicle` untouched), retired duplicate legacy `__backlot_wb_ik_assist` `SKEL_Spine2` additive pitch, and smooth open-loop setback bridging (`island_solver.rs`, `runner.rs`).
   - Replaced the discontinuous `38°` coaxial corridor step-cliff with a smooth `C¹` funnel (`0°` coaxial margin up to `55°`) and authored `max_stretch_ratio = 1.15` bottle barrel shoulder-stop (`corridor.rs`, `backlot.poc.tonic-care/manifest.toml`).
   - **Root cause of the periodic `~16–26 mm` drift:** `apply_bone_pose_overrides` (`crates/backlot-native/src/lib.rs`) dropped `PRE_EXPR_IK`'s `PH_R_Hand = Quat::IDENTITY` write because `"PH_"` is in `DEFAULT_PHYSICS_BONE_PREFIXES`, leaving RDR2's native cowboy-idle track twisting `PH_R_Hand` by `6.55°` (`141.7 mm * sin(6.55°) = 16.16 mm` arc). Admitting canonical `PH_L_Hand` / `PH_R_Hand` sockets specifically for `PRE_EXPR_IK` (while preserving all `PH_*` cloth/holster bones and ordinary clips) zeroed live `PH_R_Hand` twist to **`0.0°`** (`bone_index = 329` active).

### Phase 4 — Structural Cleanup & Command-Stream Reconciliation
1. **Eliminated Per-Tick `SetSixDofEffector` Zero-Then-Reemit Thrash (`crates/backlot-stage/src/runner.rs`):** Replaced `emit_node_effectors`' mid-tick zeroing with one end-of-tick `SceneRunner::reconcile_active_effectors` across node effectors, corridors, `DirectTouch`, and `XpbdTether`.
2. **Consolidated `SetPelvisOffset` Merging (`crates/backlot-stage/src/runner.rs`):** Replaced 4 copy-pasted merge loops and fixed unmerged corridor `SetPelvisOffset` overwrites with one tick-scoped `SceneRunner::merge_pelvis_offset_cmd` (at most one reconciled `SetPelvisOffset` per actor per tick, zero zero-then-reemit thrash, zero cross-tick accumulation, and `emit_pre_expression_island_ik` now sees all earlier pelvis offsets on the same tick).
3. **Removed Dead Retired WB-IK Scaffolding (`crates/backlot-stage/src/corridor.rs`, `runner.rs`):** Deleted dead `CorridorHysteresisState::smoothed_wb_spine2_rot` and unused clavicle/upper-arm WB-IK locals.
4. **Offline Verification:** `cargo clippy --workspace --all-targets -- -D warnings` (`0` warnings), `398/398` `backlot-stage` tests + full workspace test suite PASS, `6/6` v2 showcase lint OK, `7/7` `tonic-care` fast audit matrix PASS.

## Live Telemetry Progression (`Gen 13` -> `Gen 20` -> `Gen 21`)

| Metric (`backlot.poc.tonic-care:tonic_care_feed`, 20 fps close-up QA) | Gen 13 (Start of Phase 3 Alignment) | Gen 20 (`PH_R_Hand` dropped by `PH_*` filter) | **Gen 21 (Final Verified — 10/10 PASS)** | Gate |
| :--- | :--- | :--- | :--- | :--- |
| `prop_tip_to_mouth_error_mm` (mean / p95 / max, `n=10`) | `68.25 / — / 80.07 mm` | `16.19 / 25.86 / 25.86 mm` | **`9.71 / 19.51 / 19.51 mm`** | `< 15 / < 20 / < 25 mm` |
| `PH_R_Hand` live `local_rot` angle (`bone_index = 329`) | `6.55°` (`active=false`) | `6.55°` (`active=false`) | **`0.00°`** (`active=true`) | Neutral socket |
| `prop_grip_to_ph_hand_error_mm` | `3.06 mm` | `3.06 mm` | **`3.06 mm`** | `< 10.0 mm` |
| `active_curled_fingers` | `19` | `19` | **`19`** | `>= 10` |
| `invalid_facial_bindings` / `facial_max_scale_deviation` | `0` / `0.0` | `0` / `0.0` | **`0` / `0.0`** | `0` / `0.0` |
| `max_terrain_clearance_error_mm` / `obstacle_clip_count` | `2.58 mm` / `0` | `2.22 mm` / `0` | **`2.21 mm` / `0`** | `<= 15.0 mm` / `0` |
| `seh_fault_count` / `wrist_clamped_frames` / `max_elbow_twist_deg` | `0` / `0` / `0.00°` | `0` / `0` / `0.00°` | **`0` / `0` / `0.00°`** | `0` / `0` / `<= 35.0°` |
| `pre_ik_vs_post_ik_err_mm` | — | `2.45 mm` | **`3.12 mm`** | Info |
| `qa evaluate-live-report --strict` | FAIL | `9/10` | **`10/10 PASS`** | `10/10` |

## Archived Evidence Artifacts

- [`gen21_qa_summary.json`](gen21_qa_summary.json) — Exact `Gen 21` `metrics`, `PH_R_Hand` socket state (`bone_index=329`, `0.0°`), `capture_stats`, and all 10 `probe_samples`.
- [`before_gen20_ph_hand_drift.png`](before_gen20_ph_hand_drift.png) — `Gen 20` (`t = 1.10 s`) before `PH_R_Hand` filter admission, showing RDR2's `6.55°` cowboy-idle socket twist pushing the bottle neck high toward the partner's upper lip/nose (`16.19 mm` mean / `25.86 mm` max).
- [`after_gen21_peak_entry.png`](after_gen21_peak_entry.png) — `Gen 21` (`t = 3.40 s`) peak coaxial mouth entry after `PH_R_Hand` zeroing (`0.0°`): bottle neck centered cleanly inside open lips with natural elbow, wrist, and 19 curled finger joints.
- [`after_gen21_6sec_contact_sheet.png`](after_gen21_6sec_contact_sheet.png) — Full 6-second (`t = 0.05 s` to `t = 5.60 s`) 20 fps close-up contact sheet verifying smooth, drift-free mouth entry across the entire animation cycle, followed by clean teardown and native AI resumption.
