# ADR: Epic #34 Gate 0 — Native Scene Authority, Pre-Expression `crFrame` & Unified XPBD/PBIK Interaction-Island Architecture

- **Status:** Accepted — **Gate 0 PASSED** (`2026-12-08`)
- **Branch:** `spike/epic34-phase0`
- **Tracking:** GitHub Issue `#34` (`[Epic] Native Scene Authority, Pre-Expression IK & Scalable Open-World Staging`), [`docs-internal/future/EPIC_NATIVE_SCENE_AUTHORITY_AND_SCALABILITY.md`](../future/EPIC_NATIVE_SCENE_AUTHORITY_AND_SCALABILITY.md)
- **Live Testbed:** Retail `RDR2.exe` Story Mode (`direct_rage`, `single_player_safe=true`, `BacklotCore.dll` hot-reload `Gen 1 -> Gen 2`, `5/5 PASS` `live smoke`, `0` crashes, `0` SEH faults)
- **Archived Evidence:** [`docs-internal/evidence/2026-12-08-epic34-phase0/`](../evidence/2026-12-08-epic34-phase0/README.md)

---

## 1. Context & Architectural Decision

Backlot's legacy scene runtime (`crates/backlot-stage/src/runner.rs`, 16.2k LOC, plus ~3.5k LOC of post-expression Stage-2 IK/self-collision in `crates/backlot-native/src/cr_skeleton.rs`) attempted to enforce tight multi-actor contacts by fighting RAGE's Havok capsule separation, native IK, and `.yed` expression graph *after* the fact:
- 11 uncoordinated passes in `runner.rs` (including `emit_node_effectors` zeroing corridor/touch/tether effectors before later passes re-emit them, 6 conflicting `SetPelvisOffset` writers, and 5 duplicated elbow-pole collision guards);
- 1-way / 1-slot `SET_ENTITY_NO_COLLISION_ENTITY` (`[CPhysical + 0x58]`) that clobbers earlier pairs for `N >= 3` and still allows capsule rubber-banding on `N = 2`;
- Post-expression Stage-2 `crSkeleton` IK fighting RAGE's already-evaluated `.yed` forearm/shoulder/sleeve/gunbelt/coat helper bones (causing candy-wrapper wrist pinching and sleeve tearing);
- Inverted furniture staging (`affordance.rs`) placing actors on the floor in front of seats/tables and then repelling them with the same OBB.

### Decision: Option 3 — Unified Pre-Expression Interaction-Island Architecture

We reject **Option 1** (`CAnimScene` / `.ycd` VFS authoring — `BacklotFiDevice` is currently `offline-only` with zero live hooks/encoder and non-portable to RAGE 9) and **Option 2** (incremental patching of `runner.rs`), and commit to **Option 3** across 9 locked design pillars:

1. **Layer 1 — Smart Interruptible Kinematic Shell (`Candidate B1`, live-verified in Spike 0.1):**
   `FREEZE_ENTITY_POSITION(true)` (keeping `SET_ENTITY_COLLISION(true, true)` **ON**) + `SET_PED_CAN_{HEAD,LEG,TORSO,TORSO_REACT}_IK(false)` + neutral upright looping `TASK_PLAY_ANIM`. Suppresses benign capsule push-outs (`<= 0.01 mm` for `N = 2, 3+`), preserves live world combat/damage/LOS detection, eliminates floor-fall risk on crash/interrupt, and hands cleanly back to RAGE/Euphoria on damage, combat, explosions, or player cancel.
2. **Open-World Staging Policy:**
   Contextual-first (derive seat height & front normal from live scenario/skeleton + RANSAC probes, `AnchorModelCatalog` optional override) -> clean extraction (`CLEAR_PED_TASKS_IMMEDIATELY` + front-normal step-out + `GET_SAFE_COORD_FOR_PED` + `TASK_FOLLOW_NAV_MESH_TO_COORD` to an open island `>= 0.80 m` within `6.0 m`, straight-line only when `dist <= 1.8 m` with clear horizontal LOS) -> clean decline (zero clipping).
3. **Layer 2 — Unified Single-Pass Rigid-Body XPBD/PBIK Interaction-Island Solver (in `backlot-stage`, script-fiber):**
   One coupled Symmetric Gauss-Seidel Rigid-Body XPBD/PBIK solver (`16` iterations, physically scaled rotational inertia `inv_I ~ k * inv_m / L^2`, zero inner-loop trig via linearized quaternion updates, Long-Range Attachment reach coupling, unified OBB/self/inter-actor SDF push-out) followed by a **1-step exact analytical terminal polish** (`< 1 mm` hard pins, OBB/torso-aware elbow pole, exact kneeling knee-pivot arc, 3-segment curved corridor FABRIK) *before* emitting parent-local quaternions.
4. **Layer 3 — Thin Pre-Expression `crFrame` Injector (in `backlot-native`, worker-thread):**
   Inject solved local rotations & root/pelvis translations into `crFrame::m_Buffer` **before** `crmtNodeExpressions::Task` / `crmtNodeExpression::Task` so RAGE's native `.yed` expression graph drives all forearm roll, wrist, deltoid, sleeve, coat, gunbelt, and holster bones automatically. Retire ~3.5k+ LOC of Stage-2 6-DoF/swivel/clavicle/Spine3/self-collision from `cr_skeleton.rs`; Stage 2 keeps only missing-DOF copy fallback, `PostFacialAndHelper`, and `<= 15 mm` trim strictly for partial-body overlays atop live walking.
5. **Strict `.yed` Twist Convention (live-verified in Spike 0.2):**
   `SKEL_*_Forearm` is a **strict 1-DoF elbow flexion hinge (`0.0°` axial twist)**; ALL forearm pronation/supination (`±85°`) is placed on `SKEL_*_Hand.rx`.
6. **Manifest Schema & Grips (`schema_version = 2`):**
   Move anatomical sockets, corridors, waypoints, and driver curves out of scene manifests into the Body Contract (`BodyProfile` / `.bmesh`); slim manifests to per-role `[postures]` + semantic `[contacts]`; delete the 45-field `SocketSpec`. Prefer authored full-rig finger tracks + minimal local SDF clamping (`<= 15°`), with curl synthesis fallback only when `.bclip` omits finger tracks.
7. **Binary-Compatible C-ABI `v0.12`:**
   Keep `ABI_MAJOR = 0, ABI_MINOR = 12` intact; wire currently-dead `v0.12` surfaces (`AppearanceSurfaceDesc::sockets`, body scalars, `PreIkAlignmentHint::contact_overrides`) into the Island Solver via script-fiber dispatch. Defer batched N-actor hooks to `v0.13`.
8. **Procedural Orifice Animation Scope:**
   The Island Solver emits unified procedural driver signals (`oral_open`, `vaginal_dilate`, `anal_dilate`, `contact_depth_mm`) directly from solved geometry. Vanilla mouths animate live immediately via `sub1` facial bones (`FACIAL_C_Jaw`, lips, cheeks, tongue); custom anatomical cavities (`vaginal`/`anal`) consume these same drivers once downstream `#35` custom `.bmesh` + `VS3` `#21` live `fiDevice` + `VS2` `#20` G-buffer deform ship.
9. **Crate DAG & Branch Discipline:**
   Preserve strict acyclic `TIERS` (`backlot-native` and `backlot-stage` remain T2 siblings). Freeze legacy tweaks on `main`; deliver Phases 1–4 cleanly on feature branches.

---

## 2. Empirical Evidence Summary (Phase 0 Spikes)

### 2.1 Spike 0.1 — Native Disassembly, Kinematic Authority A/B & Scenario Extraction

**Static PE Disassembly (`pe_image.bin`, 11 verified RDR2 hashes):**
- `SET_ENTITY_NO_COLLISION_ENTITY` (`0xE037BF068223C38D` -> `0x2bdcdf4`): **1-slot directional pointer** at `[CPhysical + 0x58]` (flags `+0x64` = `0x11` for `thisFrameOnly=true`, `0x04` for `false`). Adding a 3rd actor overwrites slot `+0x58`.
- `TASK_PLAY_ANIM_ADVANCED` (`0x83CDB10EA29B370B` -> `0x108d3dc`): **17 arguments** (`0x00..0x80`, including `bP16`); `TranslateScriptAnimFlags` (`0x17b7894`) verified (`AF_TURN_OFF_COLLISION=1<<9`, `AF_OVERRIDE_PHYSICS=1<<10`, `AF_IGNORE_GRAVITY=1<<11`, `AF_USE_KINEMATIC_PHYSICS=1<<18`).
- `SET_PED_CAN_{HEAD,LEG,TORSO,TORSO_REACT}_IK` (`CBaseIkManager::SetDisabled` slots `3`, `6/7`, `8`, `9/13`), `IS_PED_USING_ANY_SCENARIO`, `CLEAR_PED_TASKS_IMMEDIATELY` (3 args), `IS_ENTITY_ATTACHED`, `TASK_FOLLOW_NAV_MESH_TO_COORD` (9 args), `GET_SAFE_COORD_FOR_PED` (6 args), `SET_PED_CONFIG_FLAG`.

**Live Retail `RDR2.exe` Separation Bench (`0.45 m` target separation):**

| Mode | Actors | Duration | Max XY Drift (mm) | Max Z Drift (mm) | Max Hdg Drift (°) | Final Pair Sep (m) | Outcome |
| :--- | :---: | :---: | :--- | :--- | :--- | :---: | :--- |
| `baseline_1way` (legacy) | 2 | 6 s | `[0.00, 36.04]` | `[0.4, 2.1]` | `[0.0, 0.0]` | `0.486` | **FAIL** (rubber-band push-out) |
| `baseline_1way` (legacy) | 3 | 6 s | `[50.54, 22.83, 155.10]` | `[0.73, 7.58, 9.31]` | `[0.0, 0.0, 0.0]` | `0.512` | **FAIL** (1-slot `[+0x58]` clobber) |
| `candidate_a_direct_no_preplace` (`TASK_PLAY_ANIM_ADVANCED`) | 3 | 12 s | `[91.42, 119.69, 80.16]` | `[0.53, 4.54, 4.36]` | `[0.0, 100.76, 23.67]` | `0.585` | **FAIL** (entry separation + yaw spin) |
| `candidate_a + SET_ENTITY_COLLISION(false)` (unfrozen) | 3 | 12 s | `> 19,000` | `96,170` | `> 120` | `114.97` | **FAIL** (fell through world floor!) |
| `candidate_b2` (`FREEZE + NO_COLLISION + TASK_PLAY_ANIM`) | 3 | 15 s | `[0.01, 0.00, 0.01]` | `[0.00, 0.00, 0.00]` | `[0.0, 0.0, 0.0]` | `0.450` | Pass (requires strict collision-before-unfreeze order; disables bullets) |
| **`candidate_b1` (`FREEZE_ENTITY_POSITION(true)` + Collision ON + `SET_PED_CAN_*_IK(false)` + `TASK_PLAY_ANIM`)** | **3** | **15 s** | **`[0.01, 0.00, 0.01]`** | **`[0.00, 0.00, 0.00]`** | **`[0.0, 0.0, 0.0]`** | **`0.450`** | **WINNER** (0.01 mm lock, live combat/bullets, 0 floor-fall risk, `post_hag=1.000 m`, `62/62` `crFrame` DOFs writable) |

**Live Scenario Extraction (Spike 0.1C — Seated Attached Camp NPC `292890`):**
- Before: `using_scenario=true`, `attached=true`, `height_above_ground=0.489 m`.
- Immediately at `t = 0.0 s` after `CLEAR_PED_TASKS_IMMEDIATELY(ped, true, true)`: `using_scenario=false`, `attached=false`, `height_above_ground=0.489 m` (held stationary at seat coords for 2.5 s).
- **Implication:** Extraction cleanly detaches in 1 frame, and MUST immediately step out `+0.55 m` along the seat front normal / `GET_SAFE_COORD_FOR_PED` before invoking `TASK_FOLLOW_NAV_MESH_TO_COORD`, otherwise the NPC remains inside seat geometry.

---

### 2.2 Spike 0.2 — Live `crFrame` DOF Census, Stage-1 Bug Discovery & `.yed` Transfer Function

**Unioned Live 1,280-Bone `crFrame` DOF Census (Retail `RDR2.exe`, `BacklotCore.dll` Gen 2):**

| Actor | Total Bones | Max `m_FrameSize` | Max `m_NumDofs` | Canonical Rot Writable | Core Trans Writable | Mover Tracks (5 & 6) | Right-Arm `.yed` Helpers Writable |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| Player Arthur (`66818`, idle & anim) | 1,050 | 31,568 B | 2,251 | **62 / 62 (100%)** | **24 / 24 (100%)** | **True / True** | **14** (`RB_R_ArmRoll`, `ForeArmRoll`, `Wrist01..03`, `Deltoid`, `Shoulder01/02`, `SleeveScale01/02`, `CuffFlare`, etc.) |
| Camp NPC (`236802`) | 527 | 16,768 B | 1,258 | **62 / 62 (100%)** | **24 / 24 (100%)** | **True / True** | **4** (`SKEL_R_Clavicle`, `RB_R_ArmRoll`, `RB_R_ForeArmRoll`, `PH_R_Hand`) |

**Three Real Latent Bugs Discovered in Existing Stage-1 `crFrame` Hook (`crates/backlot-native/src/cr_skeleton.rs`, to fix in Phase 2):**
1. **6 expression tasks per frame on Arthur** (`hook_pre_expr_calls / hook_matched_calls = 168 / 28 = 6.0`): Arthur's motion tree executes multiple `crmtNodeExpression(s)::Task` sub-frames per render frame (body, facial `sub1`, cloth/sleeve, etc.).
2. **Premature per-tick skip (`cr_skeleton.rs:5352`):** `state.pre_expr_gen.store(pre_expr_gen)` runs even when a secondary task had `dofs_written == 0` and blocks subsequent tasks (and second render frames at > 60 FPS) on the same `frame.tick`. Replace layers are idempotent and must write whenever target DOFs are present in `pose_entries`; only `Additive` layers require per-frame deduplication.
3. **256-bit mask truncation (`cr_skeleton.rs:903-907`, `[u64; 4]`):** Arthur's `sub0` has `762` bones (`SKEL_R_UpperArm=280`, `SKEL_R_Forearm=281`, `SKEL_R_Hand=282`, right fingers `283..320`, facial `762..940`) — ALL `>= 256`! Whenever any bone falls back to Stage 2 (`all_pre_skin_covered = false`), every right-arm and facial bone silently misses the skip mask and gets double-applied in Stage 2. Phase 2 must expand the bitmask to `[u64; 20]` (`1,280` bones).

**Live `.yed` Helper-Bone Transfer Function (12-Case Sweep on Arthur `66818`, `stage2_written = 0` on all 12 cases):**

| Input Write (`crFrame` Pre-Expression) | `RB_R_ForeArmRoll` | `RB_R_Wrist01` | `RB_R_Wrist02` | `RB_R_Wrist03` | `RB_R_ArmRoll` | `MSL_R_Deltoid` |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `SKEL_R_Forearm.rx = +60°` (`Hand = 0°`) | **`0.0°`** | **`0.0°`** | **`0.0°`** | **`0.0°`** | `-1.3°` | `-26.6°` |
| `SKEL_R_Hand.rx = +45°` (`-45.0°x`) | **`-22.5°x` (`0.50×`)** | **`-44.4°x` (`0.99×`)** | **`-22.3°x` (`0.50×`)** | **`-11.2°x` (`0.25×`)** | `-1.3°` | `-26.7°` |
| `SKEL_R_Hand.rx = -45°` (`+45.0°x`) | **`+22.5°x` (`0.50×`)** | **`+44.4°x` (`0.99×`)** | **`+22.1°x` (`0.50×`)** | **`+11.0°x` (`0.25×`)** | `-1.3°` | `-26.7°` |
| `SKEL_R_Hand.rx = +90°` (`-90.0°x`) | **`-45.0°x` (`0.50×`)** | **`-89.2°x` (`0.99×`)** | **`-44.7°x` (`0.50×`)** | **`-22.4°x` (`0.25×`)** | `-1.3°` | `-26.8°` |
| `SKEL_R_Hand.ry / rz = +45°` | `<= 0.7°` | `<= 1.4°` | `<= 0.6°` | `<= 0.3°` | `-1.3°` | `-26.7°` |
| `SKEL_R_UpperArm.rx = +45°` (`-43.0°x`) | `0.0°` | `0.0°` | `0.0°` | `0.0°` | **`+25.7°x`** (`Shoulder01 +44.8°x`) | `-27.6°y` |
| `SKEL_R_UpperArm.ry = +45°` (`-86.1°y`) | `0.0°` | `0.0°` | `0.0°` | `0.0°` | `-1.3°x` | **`-56.9°y` (`0.66×`)** |

**Visual QA Confirmation:** Close-up DX12 readback capture [`spike02_yed_closeup.png`](../evidence/2026-12-08-epic34-phase0/spike02_yed_closeup.png) at `+80°` hand pronation (`SKEL_R_Hand.rx = +80°`, `SKEL_R_Forearm.rz = +80°`, `stage2_written = 0`) confirms completely smooth skin, shirt cuff, and leather jacket sleeve twist with zero candy-wrapper pinching or cuff tearing.

---

### 2.3 Spike 0.3 — Offline Rigid-Body XPBD/PBIK Interaction-Island Solver Benchmark

Standalone zero-alloc prototype at [`crates/backlot-stage/src/island_solver_proto.rs`](../../crates/backlot-stage/src/island_solver_proto.rs) calibrated to Arthur's `.cache/qa/tonic_closeup_v7/rig_calibration.json` metrics and benchmarked in `dev-fast` (`opt-level = 1`, no LTO) across the full `5'0" Skinny` ↔ `6'5" Heavy` extreme build matrix with **zero manual per-pair tweaks**:

| Archetype | Matrix | Avg Solve (`dev-fast`) | Gate 0 Budget | Worst Contact / Corridor Err | Worst Pin / Foot / Knee Err | OBB / Self / Torso Pen | Max Elbow Twist | Wrist Clamps | Min Dilated Septum | Result |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| **1. Standing Prop-to-Mouth (`tonic-care`)** | 25 pairs (`5×5`) | **`125.5 µs`** | `< 250 µs` | **`0.00 mm`** | **`0.00 mm`** | **`0.00 mm`** | **`0.000°`** | **`0`** | `>= 20.7 mm` | **PASS** |
| **2. Asymmetric Seated + 5-OBB Table** | 4 extreme pairs | **`277.3 µs`** | `< 350 µs` | **`0.00 mm`** | **`0.00 mm`** | **`0.00 mm`** | **`0.000°`** | **`0`** | `>= 20.7 mm` | **PASS** |
| **3. 3-Actor Corridor (`Vaginal` & `Anal`) + Hip/Head Wrap + Simultaneous `Oral`** | 6 extreme trios (`3×2`) | **`249.4 µs`** | `< 500 µs` | **`2.54 mm`** (wrap **`0.00 mm`**) | **`2.40 mm`** | **`0.00 mm`** | **`0.000°`** | **`0`** | **`20.7 mm`** (`>= 10 mm`) | **PASS** |

All three procedural orifice drivers (`oral_open`, `vaginal_dilate`, `anal_dilate`) fired accurately from solved geometry with zero heap allocations inside `solve_island()`.

---

## 3. Phase 1 → Phase 4 Execution Plan & Retirement Checklist

1. **Phase 1 — Native Scene Authority (`Candidate B1`) & Open-World Staging (`backlot-native`, `backlot-stage`, `backlot-runtime`):**
   - Implement `KinematicSceneShell` (`FREEZE_ENTITY_POSITION(true)` + `SET_PED_CAN_*_IK(false)` + upright neutral `TASK_PLAY_ANIM` + smart interruption listener for damage/combat/explosions/cancel + safe teardown).
   - Replace inverted furniture staging in `affordance.rs` with contextual-first seat/table framing (`ignore_entity` on anchor prop) + Spike 0.1C scenario extraction (`CLEAR_PED_TASKS_IMMEDIATELY` + front-normal step-out + `GET_SAFE_COORD_FOR_PED` + `TASK_FOLLOW_NAV_MESH_TO_COORD`) + clean decline.
   - Live-verify `N = 2` and `N = 3` scenes in retail `RDR2.exe` (`<= 1 mm` drift, clean combat/damage handoff).
2. **Phase 2 — Production XPBD/PBIK Island Solver & Thin Pre-Expression `crFrame` Injector (`backlot-stage`, `backlot-native`):**
   - Promote `island_solver_proto.rs` to production `crates/backlot-stage/src/island_solver.rs`, replacing the 11 fragmented passes in `runner.rs` and closing dead C-ABI `v0.12` surfaces (`AppearanceSurfaceDesc::sockets`, body scalars, `PreIkAlignmentHint::contact_overrides`).
   - Fix all 3 Stage-1 `crFrame` bugs in `crates/backlot-native/src/cr_skeleton.rs` (multi-task per-frame write, `[u64; 20]` 1,280-bit mask, mover zeroing).
   - **Retire** ~3.5k+ LOC of post-expression Stage-2 6-DoF IK, swivel, clavicle, Spine3, and self-collision from `cr_skeleton.rs`; retain only missing-DOF fallback, `PostFacialAndHelper`, and `<= 15 mm` partial-body trim.
   - Live-verify `tonic-care`, seated/table, and multi-actor corridor scenes in retail `RDR2.exe` with `hook_bones_written == 0` on canonical body bones and smooth `.yed` forearm/coat deformation.
3. **Phase 3 — Schema v2 Manifests, Body-Owned Anatomy & Authored Full-Rig Grips (`backlot-stage`, `backlot-cli`, `showcase/`):**
   - Cut clean `schema_version = 2` manifests (`[postures]` + slim `[contacts]`), move anatomy sockets/corridors/drivers to Body Contract, delete 45-field `SocketSpec`, keep authored full-rig finger tracks + minimal SDF clamp (`<= 15°`) with curl fallback for fingerless clips, and migrate showcase packs + docs/LSP.
4. **Phase 4 — Cross-Scene Matrix QA & Living World Regression (`backlot-cli`, retail `RDR2.exe`):**
   - Run automated offline audit across all `5×5` build pairs + live `RDR2.exe` visual QA across standing, seated/table, and 3-actor scenes; commit dated evidence under `docs-internal/evidence/` before updating any feature status to `live-verified`.
