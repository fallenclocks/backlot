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
- **Cascading one-off procedural tweaks across limbs, grips, genital/probe chains, and corridors** — even getting **one** simple standing single-hand prop scene (`tonic-care`) close to working required chaining bespoke adjustments across arm, wrist, forearm roll, palm grasp, finger curl, spine, and pelvis rules. Without a unified whole-body and geometry-derived corridor solver, moving to legs/hips, articulated genital/tongue/finger probes, soft-tissue volumes, and `oral`/`vaginal`/`anal` corridors will repeat that same manual-tweak whack-a-mole across every posture and body build.

Fixing these one bug at a time in `SceneRunner` and post-pose `crSkeleton` hooks has hit diminishing returns. **The core problem is architectural**: Backlot currently operates as an **external post-hoc puppeteer** fighting RAGE's native task manager, Havok capsule physics, scenario system, and `.yed` `crExpressions` after RAGE has already run them, while trying to procedurally synthesize per-limb/per-grip poses that belong in a unified solver or native animation director. That model does not scale to complex multi-actor animations, open-world RDR2 camps, or RAGE 9 (`GTA VI`).

This Epic documents how the current architecture works, why specific defects keep breaking live gameplay, the 6 structural scaling walls of post-hoc puppeteering, a mandatory **Phase 0 open architecture & prior-art research spike** (to evaluate both our current approach and alternative paradigms before refactoring), and the candidate **4-Phase architectural pivot**.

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

### 3.5 Bespoke Per-Limb, Per-Grip & Per-Corridor Procedural Whack-a-Mole
Getting even the simplest 2-actor standing, single-hand bottle-feed (`tonic-care`, `F11`) close to working required chaining eight+ separate procedural heuristics across crates, where fixing one symptom repeatedly destabilized other scenes:
- **Grasp & Prop Seating (`crates/backlot-stage/src/grasp.rs`, `2,609` LOC):** Required bespoke centroid-vs-origin alignment (`109 mm` double-pivot offset), `Left`/`Right` hand-sign mirroring (`150 mm` offset), bottle taper station sliding, thumb opposition, 15-phalanx curl synthesis, and Tick-2+ live re-seating.
- **Arm, Elbow & Wrist Compensation (`crates/backlot-native/src/cr_skeleton.rs`, `10,098` LOC):** Required manual single-bone forearm roll sharing (`SIX_DOF_FOREARM_ROLL_SHARE`), 16-sample `eval_phi` free-roll grid search, `solve_continuous_elbow_swivel`, and wrist deviation clamps.
- **Coupled Full-Body Guards (`crates/backlot-stage/src/spatial_graph.rs`, `1,994` LOC):** Each cross-body assist had to be fenced off with special-case guards after breaking another scene — `!is_hand_probe` upper-spine guards (to stop `129 mm` over-penetration on `5'0" -> 6'5"`), `< 0.52 m` standing thigh-abduction gates (to stop `6810 mm/s` planted-foot skate on `corridor-qa`), `<= 55 mm/s` XY pelvis slew caps, and `probe_axis_0` lever-arm guards.
- **Corridor, Pelvic, Leg & Genital Alignment (`crates/backlot-stage/src/corridor.rs`, `4,886` LOC + `manifest.toml` `[[sockets]]` / `[[corridors]]`):** Corridor alignment still relies on hand-authored socket `offset_local` / `rotation_local_deg`, authored opening radii & `DepthWaypoint` splines, manual funnel/engagement thresholds, and ad-hoc cross-region guards. Any architecture that only fixes arms and hand grips will hit the exact same per-pose, per-body manual tweak wall on legs, hips, articulated shaft/tongue/finger probes, soft-tissue contact volumes, and `oral`/`vaginal`/`anal` corridors across `5'0"`–`6'5"` and diverse body builds.

When an isolated standing bottle feed needs that many tightly coupled per-part tweaks, individual heuristic tuning cannot generalize cleanly to complex multi-actor animations or full-body anatomical interaction.

---

## 4. Why This Approach Is Not Scalable

1. **Split-Brain Puppeteering (`runner.rs` `16.2k` LOC, `lib.rs` `19.2k` LOC, `cr_skeleton.rs` `10.1k` LOC):** Overriding RAGE externally via `TASK_STAND_STILL`, raw `SET_ENTITY_COORDS_NO_OFFSET`, and `HOLD_REPIN` guarantees endless edge cases against Rockstar's `CTask`, `CScenarioPoint`, `phSimulator`, and `CMovePed`.
2. **Post-Expression IK Cannot Scale to Composite MetaPeds or RAGE 9 (`GTA VI`):** Retail RDR2 shirts/coats/vests and GTA VI's strand hair, multi-layer baggy cloth, and pose-based muscle rigs (`US10395410B2`) are driven by `crmtNodeExpression` upstream of `crSkeleton::Update`. Rust post-IK heuristics cannot replicate hundreds of `.yed` expressions.
3. **Combinatorial Euclidean Special-Casing:** Patching each scenario (`standing` -> `hill` -> `bench` -> `table` -> `wagon` -> `bed` -> `3-actor`) in ad-hoc checks scales as $O(\text{Postures} \times \text{Furniture} \times \text{Obstacles} \times \text{NPC Tasks} \times \text{Body Builds})$.
4. **World-Space Cross-Thread Lag:** Solving contacts on the script fiber in world space breaks under breathing motion, moving vehicles/boats/trains, or subtle root slides.
5. **Creator Complexity Cliff:** Asking pack authors to hand-tune `capture_radius_m`, `pair_separation_m`, `prop_dimensions_m`, and multi-tier offsets prevents a healthy third-party modder ecosystem.
6. **Bespoke Per-Part & Per-Corridor Math Does Not Generalize Across Full Anatomy or Complex Archetypes:** Hand-crafting procedural rules per limb, grip, genital chain, and orifice breaks down across the full SFW & NSFW animation catalog Backlot targets:
   - **Lower-body & support limbs:** Thighs, knees, calves, ankles, feet, and toes across standing, kneeling, squatting, straddling, leg-wrapping, seated, supine, prone, side-lying, and all-fours postures (floor, bed, chair, lap, and wall support without distance-threshold hacks)
   - **Axial & cranial chains:** Pelvis/hips (3-DoF tilt + translation), lumbar/thoracic spine, chest, neck, head, TMJ jaw arc, lips, and flexible tongue probes
   - **Upper-body & dexterous limbs:** Clavicles, shoulders, upper arms, forearms, wrists, palms, and all 30 finger phalanges (1- and 2-handed shared prop grips, object hand-overs, body-surface wraps, and fingertip corridor probes)
   - **Genital probes, soft-tissue volumes & receiving corridors:** Articulated multi-bone penile/shaft chains (pelvis-coupled base angle + progressive curvature conformation along internal canals), soft-tissue contact volumes (`breasts`, `glutes`, `inner thighs`, `cheeks/lips`), and curved `oral`, `vaginal`, and `anal` spline corridors (capture funnels, depth/axis tracking, simultaneous multi-probe / double-contact solving, and shared rectovaginal septum floor `SEPTUM_MIN_REST_MM` / `SEPTUM_MIN_DILATED_MM`)
   - **Dynamic mid-scene transitions:** Re-gripping, posture shifts (standing -> seated -> lying), and actors joining or leaving without pose drops or manual edge re-tuning

   Scaling to hundreds of complex animations requires moving away from *"procedurally inventing grips, limb planes, and corridor offsets via per-part heuristics"* toward *"preserving full-rig authored motion and adapting all limbs, anatomy, and corridors through a single unified whole-body constraint/topology solver and geometry-derived landmarks."*

---

## 5. Research Mandate & Candidate Architecture Pivot

### Phase 0 — Open Architecture Discovery & Prior-Art Bake-Off *(Mandatory Before Implementation)*
**Important:** Whoever picks up this Epic must **NOT** treat Phases A–D below as locked. First audit our existing approach and critically evaluate Phases A–D, while researching alternative industry, modding, and academic approaches to determine whether a fundamentally simpler, cleaner, or higher-ceiling design exists.

Before modifying core runtime pipelines, evaluate at least these five architectural questions / alternatives:
- [ ] **1. Native RAGE Synchronized / Anim Scenes vs. External Puppeteering:** How much multi-actor root locking, scenario/furniture interaction, and coarse limb IK can RAGE's native scene director (`CAnimScene` / `CNmSynchronizedScene` + `.ycd` VFS streaming via `BacklotFiDevice` + native `CIkManager`) execute directly, leaving Backlot to layer only fine contact and anatomical deltas?
- [ ] **2. Unified Whole-Body Solver vs. Cascaded Per-Limb Analytic Passes:** Compare a single unified full-body solver across all actors — coupling **all limbs (`legs/knees/feet`, `pelvis/hips`, `spine`, `arms/hands/fingers`, `head/jaw/tongue`), articulated genital/shaft chains, soft-tissue contact volumes (`breasts`, `glutes`), and curved `oral`/`vaginal`/`anal` corridor constraints** in one shared objective (Position-Based Full-Body IK `PBIK` / XPBD, Jacobian Damped-Least-Squares with null-space clip tracking, Ho et al. Laplacian Interaction Mesh `#23`, or lightweight pose priors) — against our current chain of isolated per-region passes.
- [ ] **3. Authored Full-Rig Grips & Contact Markers vs. Procedural Grasp Synthesis:** Determine where `grasp.rs` bounding-box synthesis should be retired in favor of authored hand/finger tracks (`#31 W5.4`, `#33`) adapted minimally by local SDF/surface contact clamping.
- [ ] **4. AAA & Modding Ecosystem Prior Art:** Benchmark Skyrim (`OAR` / Havok behavior injection), Cyberpunk 2077 (`ArchiveXL` / workspot & scene graphs), FiveM/RedM (`CAnimScene` / synchronized scenes), Unreal Engine 5 (`Control Rig` `PBIK` + `Pose Search` / Motion Warping), and RAGE 9 patents (`US11620781B1` Building-Block Locomotion, `US20250095261A1` Runtime Retargeting / Interaction Islands, `US10395410B2` Pose-Based Muscle Deformation).
- [ ] **5. Geometry-Derived Anatomical Landmarks & Zero-Tweak Corridor Alignment:** Evaluate deriving all orifice entries, curved corridor splines, shaft/probe axes, and body-wrap surfaces automatically from calibrated rig bones, `.bmesh` / `.bsdf` signed distance fields, and C-ABI `v0.12` `AppearanceSurfaceDesc` / `SocketPoseDesc` runtime body presets (`#30`) — eliminating hand-authored `manifest.toml` socket offsets, manual corridor angles, and per-pair pelvis/limb nudges.
- **Gate 0:** Publish an Architecture Decision Record (ADR) and prototype benchmark evaluated across at least **3 distinct complex archetypes**: (1) standing prop/hand-to-mouth, (2) seated/table obstacle scene, and (3) multi-contact adult corridor + body-wrap scene (coupled legs/knees + pelvis/hips + articulated genital/finger/tongue probe -> curved `oral`/`vaginal`/`anal` corridor + free-hand breast/hip wrap across `5'0" Skinny` vs `6'5" Heavy` builds with **zero** manual per-pair tweaks). Revise or replace Phases A–D if a superior architecture wins.

### Phase A — Native Scene Root & Continuous Capsule Authority *(Replace `PairAlignBlend` + `HOLD_REPIN`)*
- [ ] Replace one-shot `SetPairwiseNoCollision` with **per-tick continuous pairwise capsule suppression** (or native synchronized-scene physics exclusion) across all active scene roles for the full lifetime of `Approaching` and `Playing`, cleanly restored on teardown.
- [ ] Replace raw `SET_ENTITY_COORDS_NO_OFFSET` + `HOLD_REPIN` loops with **atomic synchronized root authority** (shared stage origin / mover-track lock + grounded terrain plane pinning), emitting explicit `HOLD_REPIN == 0` telemetry.
- **Gate A:** Zero `HOLD_REPIN` snaps and zero backward capsule push-outs across a 2-minute live `RDR2.exe` hold at `0.45–0.65 m` separation.

### Phase B — Pre-Expression `crFrame` Full-Body & Limb IK *(Eliminate Arm, Sleeve & Joint Twist)*
- [ ] Move full-chain 6-DoF limb effectors (`SKEL_*_Clavicle`..`SKEL_*_Hand`, legs/knees/ankles/feet), pelvis/spine/head/jaw chains, articulated genital/probe chains, and `spatial_graph.rs` accommodations **upstream into `crmtNodeExpressions::Task` (`crFrame` track=0/1 DOFs)** before RAGE evaluates `.yed` expressions (completing `#13` for IK, not just base `.bclip` tracks).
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
- [ ] Pass **all** contact goals (`oral`/`vaginal`/`anal` corridors, articulated shaft/finger/tongue probes, breast/glute/hip hand wraps, and actor-to-actor leg/lap supports) to the MotionTree worker thread in **partner-skeleton-relative space** `(partner_skel_ptr, bone_idx, local_offset, local_rot)` so contacts lock instantaneously at frame $N$ without 1-frame script-fiber lag (even on breathing peds, trains, or ships).
- [ ] Derive entry points, corridor splines, opening radii, and clearances automatically from live skeletons + `.bsdf` + `AppearanceSurfaceDesc` / `SocketPoseDesc` (`#30`) so pack authors write `.bclip` + high-level `[contact_intents]` and never hand-tune offsets per limb, genital, or corridor.

---

## 6. Cross-Links
- Builds on & reorganizes `#13` (Pre-Expression `crFrame` Injection), `#14` (World-Aware Spatial Grounding), `#16` (Soft-Tissue Contact & Multi-Waypoint Spline Corridors), `#17` (6-DoF IK & QA Gates), `#18` (Universal Anatomy), `#19` (`VS1` Contact-Space Alignment), `#23` (`T1A` Affordance & Topology Retargeting), `#28`–`#31` (Animation & Live Evidence Waves), and `#30` (C-ABI `v0.12` Companion Body Framework `AppearanceSurfaceDesc` / `SocketPoseDesc`).
- Informed by [`CORRIDOR_IK_ARCHITECTURE_REVIEW.md`](../adr/CORRIDOR_IK_ARCHITECTURE_REVIEW.md) and [`2026-12-06-animation-and-contact-audit.md`](../audits/2026-12-06-animation-and-contact-audit.md).
