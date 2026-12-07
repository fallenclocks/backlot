# [Epic] Native Scene Authority, Pre-Expression IK & Scalable Open-World Staging

- **Date:** 2026-12-07
- **Baseline Commit:** `a70fdd8` (`main`)
- **Target Engine:** RAGE 8 (`RDR2.exe` Story Mode testbed) & RAGE 9 (`GTA VI`)

---

## 1. Executive Summary

Backlot's standalone kinematics are working at the millimeter level on open ground: our latest live `RDR2.exe` Story Mode capture (`game_capture.mp4` / `game_qa_report.json` via `game_visual_qa.ps1`) verified `prop_grip_to_ph_hand_error_mm = 3.06 mm`, `active_curled_fingers = 19`, `invalid_facial_bindings = 0`, `facial_max_scale_deviation = 0.0`, `wrist_clamped_frames = 0`, and `seh_faults = 0`.

Despite those gains, live open-world testing repeatedly uncovers systemic glitches whenever scenes leave an idealized open-ground testbed:
- **Target actor glitching / rubber-banding backwards** during close contact
- **Persistent arm, shoulder, and sleeve twisting** during 6-DoF hand/prop alignment
- **Complete breakdown on seated NPCs or across camp tables/furniture** (e.g., NPC stays locked in its chair `0.94 m` higher than the player while the pair gets pushed to `1.71 m` apart)

Fixing these one bug at a time in `SceneRunner` and post-pose `crSkeleton` hooks has hit diminishing returns. **The core problem is architectural**: Backlot currently operates as an **external post-hoc puppeteer** fighting RAGE's native task manager, Havok capsule physics, scenario system, and `.yed` `crExpressions` after RAGE has already run them. That model does not scale to open-world RDR2 camps or RAGE 9 (`GTA VI`).

This Epic documents how the current architecture works, why specific defects keep breaking live gameplay, the 5 structural scaling walls of post-hoc puppeteering, and the **4-Phase architectural pivot** required to scale.

---

## 2. How Our Current Approach Works (Two-Thread External Puppeteering)

Backlot splits live scene execution across two threads with no native synchronized-scene object owning the RAGE entities:

1. **Script Fiber (`Win32Rage9Ops` + `SceneRunner`, `30–60 Hz`):**
   - `start_scene` (`crates/backlot-stage/src/runner.rs:2785-2803`) locks ambient AI via `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` + `CLEAR_PED_TASKS(ped, true, false)` + `TASK_STAND_STILL` (`crates/backlot-native/src/lib.rs:7852-7892`) and emits `SetPairwiseNoCollision` **once**.
   - Stage 1 walks the mover in with `TASK_GO_STRAIGHT_TO_COORD` inside `4.5 m` (`crates/backlot-native/src/lib.rs:7936`) until `ScenePhase::Approaching` (`crates/backlot-stage/src/runner.rs:3228-3249`) sees `dist <= cap_r + 0.02` or a stalled settled handoff.
   - Stage 2 runs `init_pair_align_blend` (`crates/backlot-stage/src/runner.rs:10845-11049`), sliding actors over `0.35 s` with raw `SET_ENTITY_COORDS_NO_OFFSET` + `SET_ENTITY_HEADING` (`crates/backlot-native/src/lib.rs:9928-9975`), while `enforce_scene_holds` (`crates/backlot-native/src/lib.rs:4886-5010`) watches for horizontal drift `> 0.06 m` (`SCENE_HOLD_MAX_DRIFT_M`) or turn `> 12°` (`SCENE_HOLD_MAX_TURN_DEG`) and snaps the NPC back (`HOLD_REPIN`).
   - `emit_node_corridors` solves `spatial_graph.rs`, 6-DoF effectors, fingers, and facial/soft-tissue overrides using `WorldSnapshot` from frame $N-1$ and queues writes into `CrSkeletonWriteQueue`.
2. **MotionTree Worker Threads (`cr_skeleton_hook.rs`):**
   - `crmtNodeExpressions::Task` / `crmtNodeExpression::Task` (`crates/backlot-native/src/cr_skeleton_hook.rs:1812-1859`) only writes base `.bclip` tracks (`PostAnimPreSkinning` / Stage 1) when pre-expression hooks are active.
   - `crFrame::FastPoseAndUpdate` (`cr_skeleton_hook.rs:1889-1926`) finishes RAGE's native `.yed` expressions (`RB_*`, `MH_*`, `SH_*`, `PH_*`, clothing layers) and builds `m_ObjectTransforms`.
   - `run_stage2_pipeline` (`cr_skeleton_hook.rs:1778-1810`) runs **after** `FastPoseAndUpdate`, mutating `m_LocalTransforms` for `PostBasePoseProcedural`, `PostFacialAndHelper`, self-collision pushouts, pelvis offset, 2-bone pins, and `apply_live_six_dof_effectors_with_swivels` (`crates/backlot-native/src/cr_skeleton.rs:3381`), followed by extra `crSkeleton::Update` rebuilds.

---

## 3. What Keeps Breaking in Live Gameplay (Code & Live Trace Post-Mortem)

### 3.1 Target Actor Glitching & Rubber-Banding Backwards
Two mechanisms directly push the NPC away while Backlot snaps them back:
1. **One-shot `SET_ENTITY_NO_COLLISION_ENTITY` expires immediately:** `SceneCommand::SetPairwiseNoCollision { suppress: true }` is emitted **only once** at scene start (`runner.rs:2797`) and calls `SET_ENTITY_NO_COLLISION_ENTITY(ea, eb, true)` (`lib.rs:7840-7847`), where arg 3 is `thisFrameOnly = true`. One frame later, pairwise ped collision is back on! At `pair_separation_m = 0.645 m`, two `~0.40 m`-radius Havok ped capsules overlap every tick, pushing the NPC backwards out of contact.
2. **`enforce_scene_holds` vs. RAGE Physics / `CMovePed`:** Once pushed `> SCENE_HOLD_MAX_DRIFT_M` (`0.06 m`), `enforce_scene_holds` (`lib.rs:4956-5006`) executes `CLEAR_PED_TASKS` + `TASK_STAND_STILL` + `SET_ENTITY_COORDS_NO_OFFSET` (`HOLD_REPIN`), teleporting the NPC forward back into the overlapping capsule, creating visible backward-then-forward rubber-banding.
3. **Unowned Mover Tracks:** `PairAlignBlend` drives world position with `SET_ENTITY_COORDS_NO_OFFSET` without owning `CF_TRACK_MOVER_TRANS` / `CF_TRACK_MOVER_ROT` or synchronized-scene root physics.

### 3.2 Persistent Arm, Shoulder & Sleeve Twisting
1. **All 6-DoF IK and Spatial Graph Overrides Run *Post-Expression*:** Even though `crmtNodeExpressions::Task` hooks exist for base `.bclip` tracks, `apply_live_six_dof_effectors_with_swivels`, `PostBasePoseProcedural`, and self-collision pushouts execute **after** `crFrame::FastPoseAndUpdate` (`cr_skeleton_hook.rs:1778-1925`). At that point, RAGE has already baked helper bones (`RB_*_ArmRoll`, `RB_*_ForeArmRoll`, `MH_*_Elbow`, `SH_*_Shoulder*`, `PH_*_Hand`) and MetaPed garment sub-skeletons for the **pre-IK** arm pose.
2. **Incomplete Manual Twist Compensation:** `cr_skeleton.rs:3604-3626` compensates for only one roll helper (`forearm_roll_idx` via `SIX_DOF_FOREARM_ROLL_SHARE`). Upper-arm bicep roll (`RB_*_ArmRoll`), shoulder helpers (`SH_*`), and multi-layer coat/shirt sleeves remain locked to the stale pre-IK solve, producing visible sleeve/forearm twist.
3. **Frame-Local Discrete Search & Prop Attachment Lag:** `AlignNormal` re-evaluates `16` discrete roll samples (`eval_phi` + `solve_continuous_elbow_swivel`, `cr_skeleton.rs:3535-3586`) every frame from `world_to_entity_object` without joint-space trajectory damping, while props attached natively to `PH_R_Hand` (`ATTACH_ENTITY_TO_ENTITY`) reflect post-expression hand edits inconsistently relative to `.yed` helper passes.

### 3.3 Seated NPCs, Camp Tables & Furniture (`2026-12-07` Live Capture Failure)
Live QA capture on a seated camp NPC (`ped=199426`) across a table from Arthur (`ped=71682`) failed with `prop_tip_to_mouth_error_mm = 1339.66 mm` (`E1201`) and `hook_six_dof_solved == 0` due to four compounding flaws:
1. **Blind Straight-Line Approach Within `4.5 m`:** `navigate_to_anchor` (`lib.rs:7936`) switches unconditionally to `TASK_GO_STRAIGHT_TO_COORD` below `4.5 m`, walking Arthur straight into the camp table until stalled at `1.13 m`. `ScenePhase::Approaching` (`runner.rs:3228`) treats `dist <= cap_r + 0.02` (`1.25 + 0.02`) as `arrived = true` with zero obstacle/LOS check.
2. **Seated Scenarios Survive `CLEAR_PED_TASKS`:** `set_ambient_ai_lock` (`lib.rs:7868`) calls `CLEAR_PED_TASKS(ped, true, false)` (`immediately = false`). Prop-attached `CScenarioPoint` seated NPCs remain locked to the bench/chair capsule (`SKEL_L_Calf` stuck at `78°` bent knee in `skel_target`, root elevated `+0.94 m` at `z = 95.74` vs ground `94.80`).
3. **Broken Midpoint Staging Inside Obstacles:** `init_pair_align_blend` (`runner.rs:10869-10992`) skips ground-Z matching whenever `|targ_z - init_z| > 0.35 m` (preserving chair height `95.74` instead of standing ground), places `pair_midpoint` inside the table (with `grounding.rs:2238` searching only `<= 0.35 m` offsets), and RAGE physics pushes the overlapping actors back out to `1.71 m` apart.
4. **`HOLD_REPIN` Thrash:** `enforce_scene_holds` fights the bench constraint (`HOLD_REPIN` `count=30+`) while `SceneRunner` cleanly zeros `reach_gate = 0.0` (`runner.rs:9270-9289`), leaving the bottle at Arthur's hip.

### 3.4 Cross-Thread Phase Lag & Multi-Space Calibration Fragility
- Script-fiber IK solves `WorldSnapshot` from frame $N-1$ against worker-thread `RageMat34V` `parent_matrix` from frame $N$.
- Every pose crosses 5 spaces (`z_up_rh` `-Y` -> RAGE `+Y` `R_z(pi)` -> `LiveRestBone` conjugation -> `PH_*` socket -> `manifest.toml` offsets); small upstream root drifts amplify into wrist twist and corridor miss.

---

## 4. Why This Approach Is Not Scalable

1. **Split-Brain Puppeteering (`runner.rs` `16.2k` LOC, `lib.rs` `19.2k` LOC, `cr_skeleton.rs` `10.1k` LOC):** Overriding RAGE externally via `TASK_STAND_STILL`, raw `SET_ENTITY_COORDS_NO_OFFSET`, and `HOLD_REPIN` guarantees endless edge cases against Rockstar's `CTask`, `CScenarioPoint`, `phSimulator`, and `CMovePed`.
2. **Post-Expression IK Cannot Scale to Composite MetaPeds or RAGE 9 (`GTA VI`):** Retail RDR2 shirts/coats/vests and GTA VI's strand hair, multi-layer baggy cloth, and pose-based muscle rigs (`US10395410B2`) are driven by `crmtNodeExpression` upstream of `crSkeleton::Update`. Rust post-IK heuristics cannot replicate hundreds of `.yed` expressions.
3. **Combinatorial Euclidean Special-Casing:** Patching each scenario (`standing` -> `hill` -> `bench` -> `table` -> `wagon` -> `bed` -> `3-actor`) in ad-hoc checks scales as $O(\text{Postures} \times \text{Furniture} \times \text{Obstacles} \times \text{NPC Tasks} \times \text{Body Builds})$.
4. **World-Space Cross-Thread Lag:** Solving contacts on the script fiber in world space breaks under breathing motion, moving vehicles/boats/trains, or subtle root slides.
5. **Creator Complexity Cliff:** Asking pack authors to hand-tune `capture_radius_m`, `pair_separation_m`, `prop_dimensions_m`, and multi-tier offsets prevents a healthy third-party modder ecosystem.

---

## 5. Scalable Architecture Pivot (4-Phase Epic Breakdown)

### Phase A — Native Scene Root & Continuous Capsule Authority *(Replace `PairAlignBlend` + `HOLD_REPIN`)*
- [ ] Replace one-shot `SetPairwiseNoCollision` with **per-tick continuous pairwise capsule suppression** (or native synchronized-scene physics exclusion) across all active scene roles for the full lifetime of `Approaching` and `Playing`, cleanly restored on teardown.
- [ ] Replace raw `SET_ENTITY_COORDS_NO_OFFSET` + `HOLD_REPIN` loops with **atomic synchronized root authority** (shared stage origin / mover-track lock + grounded terrain plane pinning), emitting explicit `HOLD_REPIN == 0` telemetry.
- **Gate A:** Zero `HOLD_REPIN` snaps and zero backward capsule push-outs across a 2-minute live `RDR2.exe` hold at `0.45–0.65 m` separation.

### Phase B — Pre-Expression `crFrame` Full-Body & Limb IK *(Eliminate Arm & Sleeve Twist)*
- [ ] Move full-chain 6-DoF limb effectors (`SKEL_*_Clavicle`..`SKEL_*_Hand`, legs) and `spatial_graph.rs` spinal/pelvic accommodations **upstream into `crmtNodeExpressions::Task` (`crFrame` track=0/1 DOFs)** before RAGE evaluates `.yed` expressions (completing `#13` for IK, not just base `.bclip` tracks).
- [ ] Let RAGE's own `crmtNodeExpression` compute `RB_*_ArmRoll`, `RB_*_ForeArmRoll`, `MH_*_Elbow`, `SH_*`, `PH_*`, and all garment sub-skeletons cleanly from the solved IK pose.
- [ ] Replace per-frame 16-sample `eval_phi` global search with **warm-started, damped continuous differential IK** seeded from the previous frame's `(shoulder, upper, elbow_swivel, wrist)` state; restrict Stage-2 post-`FastPoseAndUpdate` writes strictly to `<= 15 mm` terminal contact micro-trim.
- **Gate B:** Zero visible sleeve/forearm/shoulder twist during `tonic-care` close-ups (`max_elbow_twist_deg <= 12°`, `wrist_clamped_frames == 0`, smooth forearm mesh weight).

### Phase C — Scenario-, Seat- & Navmesh-Aware Pre-Flight Staging Solver *(Fix Camp Tables & Chairs)*
- [ ] Inspect target actor state **before committing to Stage-2** (`IS_PED_USING_ANY_SCENARIO` / vehicle / attachment / ground height delta + navmesh path + line-of-sight probe between `init_pos` and `targ_pos`).
- [ ] Support two clean, deterministic outcomes instead of forcing collision inside furniture:
  1. **Contextual Variant:** If the pack authors a seated/table interaction node (`PostureState::Seated`), route to an unobstructed seat/standing slot with table-clearance constraints.
  2. **Clean Extraction to Staging Island:** If standing scene is required, explicitly unseat the scenario NPC cleanly (verified `CLEAR_PED_TASKS_IMMEDIATELY` hash + ground-Z settle check) and navmesh-route the pair to an **unobstructed open staging island (`>= 0.80 m` clear radius)** anchored from unobstructed terrain — never placing `pair_midpoint` inside a table or wall, and cleanly aborting with a clear UI status if no reachable island exists.
- **Gate C:** Live `F11` test on seated Horseshoe Overlook camp-table NPC either extracts cleanly to open ground (`prop_tip_to_mouth_error_mm < 15.0 mm`) or declines cleanly with zero clipping/elevation glitch.

### Phase D — Partner-Relative Worker-Thread Contact Frame & Minimal Pack Authoring
- [ ] Pass socket/corridor goals to the MotionTree worker thread in **partner-skeleton-relative space** `(partner_skel_ptr, bone_idx, local_offset, local_rot)` so contacts lock instantaneously at frame $N$ without 1-frame script-fiber lag (even on breathing peds, trains, or ships).
- [ ] Slim `manifest.toml` authoring down to `.bclip` + high-level semantic intents (`[contact_intents]`), deriving separation, reach, capture radius, and clearances automatically from live skeleton metrics and `spatial_graph.rs`.

---

## 6. Cross-Links
- Builds on & reorganizes `#13` (Pre-Expression `crFrame` Injection), `#14` (World-Aware Spatial Grounding), `#17` (6-DoF IK & QA Gates), `#19` (`VS1` Contact-Space Alignment), `#23` (`T1A` Affordance & Topology Retargeting), `#28`–`#31` (Animation & Live Evidence Waves).
- Informed by [`docs/CORRIDOR_IK_ARCHITECTURE_REVIEW.md`](../CORRIDOR_IK_ARCHITECTURE_REVIEW.md) and [`docs/audits/2026-12-06-animation-and-contact-audit.md`](../audits/2026-12-06-animation-and-contact-audit.md).
