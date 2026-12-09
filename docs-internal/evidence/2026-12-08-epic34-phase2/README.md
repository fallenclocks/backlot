# Epic #34 Phase 2 — Live Retail `RDR2.exe` Verification Evidence (`2026-12-08`)

- **Branch:** `feat/epic34-phase2-pre-expr-ik`
- **Build / Runtime:** `RDR2.exe` Story Mode (retail Steam testbed, `direct_rage`, `single_player_safe=true`), zero-restart `BacklotCore.dll` hot-reload `Gen 5 -> Gen 12` (`0` crashes, `0` SEH faults, `0` error logs)
- **Scenes / Partners Verified Live:** `backlot.poc.tonic-care:tonic_care_feed` (`initiator=66818` Arthur Morgan with both `target=345138` Molly O'Shea and `target=287259` Dutch van der Linde)

## What Shipped in Phase 2

1. **Stage-1 Pre-Expression `crFrame` Hook Fixes (`crates/backlot-native/src/cr_skeleton.rs`):**
   - Expanded Stage-1 bone mask from `[u64; 4]` (256 bones) to `[u64; 20]` (**1,280 bones**), covering `SKEL_R_UpperArm (280)`, `SKEL_R_Forearm (281)`, `SKEL_R_Hand (282)`, all 38 finger phalanges, and facial sub-skeletons (`canonical_rot=62/62`, `missing_rot=0` live).
   - Fixed `ActorSlotExecState` multi-task `crmtNodeExpressions` dedup (`pre_expr_last_buf_ptr`) so early 0-write/partial expression sub-tasks never lock out the main body `.yed` task while additive layers still never double-apply.
2. **Pre-Expression IK Layer Contract & Stage-2 Fighting Retirement (`crates/backlot-bridge/src/types.rs`, `crates/backlot-native/src/lib.rs`):**
   - Added `PRE_EXPR_IK_CLIP_HASH` / `PRE_EXPR_IK_MASK_HASH` routed strictly to Stage-1 `PostAnimPreSkinning` at `priority = 18` (after base `.bclip` `10` and partial overrides `15`, before `.yed`).
   - Suppressed Stage-2 `live_six_dof_effectors`, Stage-2 `live_ik_pins` (per solved limb), and Stage-2 `self_collision` (`sc.enabled = false`) whenever `PRE_EXPR_IK` is active on an actor.
3. **Production Pre-Expression XPBD/PBIK Island Solver (`crates/backlot-stage/src/island_solver.rs`, `crates/backlot-stage/src/runner.rs`):**
   - Strict 1-DoF elbow hinge (`0.000°` forearm axial twist), routing all pronation/supination (`±85°`) onto `SKEL_*_Hand.rx` in anatomical twist-before-swing order (`q_loc = q_twist * q_swing_hand`, `±68°` flexion, `45°` ulnar / `28°` radial deviation) so native RAGE `.yed` drives `RB_*_ForeArmRoll`, `RB_*_Wrist01..03`, and `RB_*_ArmRoll`.
   - **Gen 12 General Kinematic Stability Fixes** (eliminating the live Gen 11 Dutch `90° / 300 mm` single-frame upward elbow snap and `106 mm` entry pop across all heights, slopes, yaws, and coat builds):
     1. Clamped `TorsoEllipsoid` lateral half-width inside each actor's live glenohumeral shoulder span (`half_sh - 0.85 * arm_radius`) and realistic ribcage posterior depth (`<= 0.13 m`) so coat/holster/satchel meshes (`chest_width_mm = 445` vs `shoulder_width_mm = 370`) never place an actor's own hanging arm inside their torso collider.
     2. Anchored `max_elbow_z` strictly to invariant `target_world.z` instead of `wrist_tgt.z`, breaking the positive feedback loop where downward prop tilt raised `wrist_tgt.z` and relaxed the vertical elbow guard.
     3. Replaced stateless global `[-70°..+70°]` swivel argmin with a continuous physiological trust region (`±8.5°/tick` around parallel-transported `prev_pole`), added `prev_arm_hand_rots` free-axis roll continuity, mirror-symmetric fresh-engagement seeding, and automatic cache reset on goal disengagement.
     4. Emitted true per-bone `BonePoseOverride::weight` so Stage-1 `crFrame` composites smoothly over live idle + base `.bclip` layers with zero entry/exit discontinuity.
   - Damped fixed-point lever-arm convergence (`< 0.5 mm` tip accuracy) and open-loop axial / post-IK radial hybrid corridor evaluation.
4. **Teardown Guard & Post-Scene NPC AI Resumption (`crates/backlot-runtime/src/lib.rs`, `crates/backlot-native/src/lib.rs`):**
   - Active-scene & fading-release teardown guard on direct `shutdown()` / hot-reload / unload (idempotent `restored_game_state`, zero natives on `SafetyGate` trip).
   - `set_ambient_ai_lock(actor, false)` releases the kinematic shell first, clears `SET_PED_KEEP_TASK(false)` / `CLEAR_PED_SECONDARY_TASK` / `CLEAR_PED_TASKS(true, true)` / `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS(false)`, and (when peaceful) jumpstarts preemptable `TASK_WANDER_IN_AREA` (8 m radius for camp/mission NPCs) or `TASK_WANDER_STANDARD` (ambient peds) so NPCs resume camp scenarios (`Dutch: IS_PED_USING_ANY_SCENARIO=true`) or natural camp movement (`Molly: >14 m walk`) instead of standing frozen in `CTaskDoNothing`.

## Live Telemetry Progression (`Gen 5` -> `Gen 11` -> `Gen 12`)

| Metric (`Entity 66818`, `tonic_care_feed`) | Gen 5 (Legacy Stage-2 IK) | Gen 11 (Tall Partner Dutch Snap) | Gen 12 (Final Phase 2 — Molly & Dutch) |
| :--- | :--- | :--- | :--- |
| `six_dof_solved` / `ik_pins_solved` | `4,568` / active | `0` / `0` | **`0` / `0`** (retired on active scenes) |
| `pre_expr_dofs` (`canonical_rot`) | dropped bones `>= 256` | `62/62` | **`62/62`** (`missing_rot=0`) |
| Elbow Z relative to shoulder (Dutch `287259`, full 4s cycle) | backward kink / `+6.5 cm` | **`-1.7 cm` snap** (`+18 cm` 1-frame jump on peak entry) | **`-27.6 cm` to `-16.9 cm`** (`60/60` 15 fps frames & `32/32` samples below shoulder) |
| `SKEL_R_Hand.z` vs partner `SKEL_Head.z` (Dutch) | twisted / misaligned | **`+14.4 cm`** (bottle inverted vertically over eyes/forehead) | **`-7.4 cm` to `+2.3 cm`** (bottle cleanly entering open mouth) |
| `max_elbow_twist_deg` / `wrist_clamped_frames` | candy-wrapper (`168.7°`) | `0.00°` / `0` | **`0.00°` / `0`** (on both Molly & Dutch) |
| `prop_grip_to_ph_hand_error_mm` / `active_curled_fingers` | — | — | **`3.06 mm` / `19`** (both Molly & Dutch) |
| Post-stop NPC AI resumption | idle indefinitely | `AI_RELEASE` verified | **`AI_RELEASE` verified live** (`ped=287259 mission=true resume=wander_in_area`; Molly `>14 m` camp walk) |
| `seh_faults` / error log entries / `live smoke` | `0` / `0` / `5/5` | `0` / `0` / `5/5` | **`0` / `0` / `5/5 PASS`** (`260 ms`) |

## Curated Visual Evidence

- [`before_gen5_twisted_arm.png`](before_gen5_twisted_arm.png) — Gen 5 live capture showing Arthur's backward-kinked right elbow and twisted wrist under legacy Stage-2 post-hoc IK.
- [`before_gen9_ramp_elbow_flip.png`](before_gen9_ramp_elbow_flip.png) — Gen 9 live user-camera frame (`frame_0004`) showing the entry/exit ramp branch flip on Molly.
- [`before_gen11_dutch_snap.png`](before_gen11_dutch_snap.png) — Gen 11 live user-camera frame (`frame_0005`) capturing the peak-entry upward elbow snap (`el_dz = -1.7 cm`) and vertical bottle flip over Dutch's forehead (`+14.4 cm`).
- [`after_gen12_dutch_peak_entry.png`](after_gen12_dutch_peak_entry.png) — Gen 12 live side-profile peak-entry frame on Dutch (`287259`): elbow cleanly below shoulder (`-16.9 cm`), bottle aligned cleanly into Dutch's open mouth, zero snap.
- [`after_gen12_dutch_15fps_p1.png`](after_gen12_dutch_15fps_p1.png) & [`after_gen12_dutch_15fps_p2.png`](after_gen12_dutch_15fps_p2.png) — Full 60-frame 15 fps (`4.0 s`, every 67 ms) live verification contact sheets on Dutch (`287259`) confirming `60/60` smooth frames with zero upward elbow snap or bottle inversion (paired with 20 fps side & close-up `.mp4` video audits on both Molly and Dutch).
- [`after_gen10_peak_entry_side.png`](after_gen10_peak_entry_side.png) — Gen 10 live close-up side profile at peak mouth entry on Molly (`16/16` clean).
- [`after_gen8_peak_entry.png`](after_gen8_peak_entry.png) & [`after_gen8_side_profile.png`](after_gen8_side_profile.png) — Earlier Gen 8 close-up front/side captures.
