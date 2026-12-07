# Backlot — Unified Execution Backlog & Epic Map

**Created:** 2026-12-06 (baseline `main` at `e806a06`)  
**Sources Consolidated:**
- [`docs/audits/2026-12-06-session-handoff.md`](../audits/2026-12-06-session-handoff.md) (CI status, P3 live checks, `D1`–`D4`, `F1`–`F14`, doc debt, process gaps)
- [`docs/audits/2026-12-06-animation-and-contact-audit.md`](../audits/2026-12-06-animation-and-contact-audit.md) (code-verified animation, staging, IK, corridor, and live wiring gaps)
- [`docs/future/BODY_FRAMEWORK_BACKLOT_HANDOFF.md`](BODY_FRAMEWORK_BACKLOT_HANDOFF.md) (Backlot-side C-ABI `v0.12` appearance/micro-solver hooks and companion Body Framework boundary)
- [`docs/ROADMAP.md`](../ROADMAP.md) (existing GitHub epics `#19`–`#27` and status-label contract)

---

## 1. Locked Owner Decisions (2026-12-06)

1. **`F1` Soft Tissue Rollout:** **Bone-driven helper-bone allow-list first**, then the `VS2` (`#20`) native RAGE G-buffer renderer hook as the long-term full-fidelity path. The two paths are complementary: populating `backlot-native`'s empty helper-bone allow-list yields visible soft-tissue/spring response on 100% vanilla bodies in weeks and unblocks companion breast/body physics, while `VS2` adds pixel-accurate G-buffer deformation and `T2A` strain micro-materials.
2. **`F3` Lying & Non-Standing Postures:** **Keep the game entity upright and tilt via the root bone first** to avoid fighting RAGE's upright ped physics capsule; revisit entity tilting only if root-bone tilt proves insufficient in live RDR2 QA.
3. **Offline-First Execution & `live-verified` Evidence Bar:** Maximize **offline implementation, unit/mock tests, and headless verification first** before launching `RDR2.exe`. No row in `docs/ROADMAP.md` is promoted to `live-verified` until dated evidence (`backlot-cli live cycle` JSON report + trimmed native trace under `docs/evidence/`) is committed and cited.

### Explicitly Out of Scope (Do Not Touch Unless Raised)
- **Child-casting block** (deferred to a separate session).
- **Legs** (reported fine; earlier oddity traced to starting from a seated pose).
- **`backup/sprint-abcd`** (local-only unmerged legacy branch with 57 conflicts).
- **Git / PR discipline:** Never push, merge, or open PRs without explicit owner request; keep source files CRLF.

---

## 2. Sequenced Execution Waves (Offline-First)

Size guide: **S** = days · **M** = 1–2 weeks · **L** = 2+ weeks.  
Mode guide: **Offline** = fully implementable & verifiable without launching `RDR2.exe` · **Hybrid** = offline implementation + live RDR2 probe · **Live** = requires retail `RDR2.exe` Story Mode.

---

### Wave 0 — CI Health & Doc Hygiene *(Offline · S)*
*Restores a clean green CI signal on `main` and removes known documentation drift before feature work starts.*

| ID | Task | Mode | Size | Existing Epic | Acceptance Criteria |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **W0.1** | **Fix red Linux CI in `backlot-native`:** Gate the 18 Windows-only imports/items causing strict clippy failures on Linux (`#[cfg(windows)]` or targeted non-Windows allows). | Offline | S | CI / `#11` | `cargo clippy --workspace --all-targets -- -D warnings` passes on both Windows and Linux targets. |
| **W0.2** | **Quick doc-drift cleanup:** Fix duplicate `Unreleased` section in `CHANGELOG.md`; reconcile `belly_bulge` threshold (`0.45` in `CUSTOM_BODY_AND_MORPH_CONTRACT.md` vs `0.55` in `crates/backlot-stage/src/body_mesh.rs:1044`); fix `[[anchor_models]]` field names in `docs/sdk-primitives-roadmap.md`; clarify single current ABI version statement across docs. | Offline | S | Docs | `abi_parity` & `docs_parity` tests pass; zero conflicting constants across contract docs and Rust code. |
| **W0.3** | **Doc consolidation & CI guardrails:** Scope/merge overlapping architecture & roadmap docs; add CI checks for broken markdown links, unindexed `SUMMARY.md` pages, and undocumented `manifest.schema.json` keys. | Offline | S | Docs | Docs CI job catches broken links, unindexed pages, and undocumented manifest keys. |

---

### Wave 1 — P0 Clip Playback Defects (`D1`–`D4`) *(Offline · S–M)*
*Every authored clip and pack hits these defects today; fix them in the engine before expanding staging or authoring.*

| ID | Audit Ref | Task | Mode | Size | Acceptance Criteria |
| :--- | :---: | :--- | :---: | :---: | :--- |
| **W1.1** | **D1** | **Fix default bone masks dropping finger & face tracks:** Add an animation-bone predicate covering the 22 body bones + 38 extended finger bones + facial prefixes (`FB_`, `FACIAL_`, `FACE_`) so `preserve_cloth_hair = true` strips only cloth/hair/physics helpers; honor named finger bones in `bone_mask.bones`. | Offline | S | Unit test proves a finger track and jaw track survive both the default full-body mask and a hand mask naming them. |
| **W1.2** | **D2** | **FPS-independent root motion:** Replace per-tick raw root delta addition (`direct_clip.rs:132-157`, `runner.rs:4483-4491`) with root-pose difference sampled at clip time `t_prev` vs `t_curr` scaled by playback rate. | Offline | S | Unit test proves the same clip travels identical distance at 30 Hz and 60 Hz ticks. |
| **W1.3** | **D3** | **Non-looping stage crossfade:** Hold a non-looping node's final frame at full weight until its successor fades in and blend across the transition window so combined clip weights always sum to `1.0`. | Offline | S–M | Unit test proves no tick across a two-node non-looping transition drops combined clip weight below `1.0`. |
| **W1.4** | **D4** | **Default `clips_dir` & missing-clip lint:** Default `assets.clips_dir` to `"clips"` in `RuntimeHost` (matching offline `audit`), log each missing `.bclip` once, and fail `backlot-cli lint` when any `bclip_path` does not resolve to a file. | Offline | S | Pack omitting `clips_dir` loads `"clips/"` automatically; `backlot-cli lint` errors on broken `bclip_path`. |

---

### Wave 2 — Multi-Actor Staging, Postures, Collision & Scene Flow (`F2`, `F3`, `F4`, `F6`, `F11`) *(Offline-first · M–L)*
*Builds the structural staging foundation—and resolves `F2` (N-actor keying) and `F3` (lying/all-fours postures) **before** freezing C-ABI `v0.12` so the companion ABI doesn't hardcode 2-actor standing assumptions.*

| ID | Audit Ref | Task | Mode | Size | Existing Epic | Acceptance Criteria |
| :--- | :---: | :--- | :---: | :---: | :--- | :--- |
| **W2.1** | **F2** | **N-actor staging & composite contact keying:** Key corridor smoothing, depth history, telemetry, and ownership by `(source_actor, target_actor, socket)` instead of socket name alone; stage approach/alignment for all roles (not just `roles[0..2]`); allow per-role gaze targets; size foot-probe & bone budgets dynamically from scene actors. | Offline | M–L | `#19` (`VS1`) | 3-actor & 4-actor `SceneRunner` tests pass with zero state collision; 3-actor showcase pack passes `backlot-cli audit`. |
| **W2.2** | **F3** | **Non-standing postures & surface support (Decision 2: upright entity + root-bone tilt):** Add `Supine`, `AllFours`, and `SideLying` to `PostureState` (`manifest.rs` + `manifest.schema.json`); define multi-point surface supports (back, buttocks, knees, hands); read `surface_height_m`; wire `affordance.rs` scanner into `SceneRunner`; build posture-aware collision rigs. | Offline | L | `#19`, `#23` (`T1A`) | Headless `MockBridge` & `audit` tests verify bed/seat/floor support and root-bone tilt across standing, kneeling, seated, prone, supine, and all-fours. |
| **W2.3** | **F6** | **Live overlap push-out & missing body volumes:** Invoke existing `body_proxy.rs:1407` push-out per tick as a capped root/limb correction; add neck, hand, breast, and glute collision parts to `ActorBodyVolume`; extend self-collision beyond arm-vs-torso. | Offline | M | `#19` | `audit` & `MockBridge` tests confirm overlapping actors separate cleanly and breast/glute volumes resolve hand/torso contacts. |
| **W2.4** | **F4** | **Actor-to-actor bone attachment:** Add attach/release `SceneCommand` (backed by RAGE entity-attach native + per-tick relative root constraint fallback) authored per node in `manifest.toml`, with guaranteed teardown on scene end. | Hybrid | M | `#19` | Mock + runner tests verify carry/lift/lap attachment and clean release on normal end and abort. |
| **W2.5** | **F11** | **Scene flow depth:** After `D3`, add exit/aftermath node kind triggered on scene end, weighted/random `EdgeSpec` branching, mid-scene contact-anchor re-alignment on node entry, and runtime handling of `posture_out`. | Offline | M | `#24` (`T1B`) | Runner tests verify exit stages, weighted transitions, mid-scene re-alignment, and `posture_out` handoff. |

---

### Wave 3 — Contact, Corridor Precision & Live IK Reach (`F5`, `F8`, `F9`, `F10`, `F13`, `F14-slice`) *(Offline-first · M–L)*
*Upgrades corridor solving from straight-line authored constants to spline-accurate, body-measured, hysteresis-gated contact and expands live IK beyond hands/feet.*

| ID | Audit Ref | Task | Mode | Size | Existing Epic | Acceptance Criteria |
| :--- | :---: | :--- | :---: | :---: | :--- | :--- |
| **W3.1** | **F5** | **Head, pelvis & spine effectors + `align_mode` + IK-disable flags:** Accept head, pelvis, and spine 6-DoF effectors in `backlot-native` (`lib.rs:7994-8006`), honor `align_mode` for axis-only symmetric props, and configure real RAGE leg/torso/head IK-disable flags (currently test-only). | Hybrid | M | `#19` (`VS1`) | Unit tests cover head/pelvis/spine live dispatch & `align_mode`; ready for Wave 6 RDR2 kiss/hip-contact run. |
| **W3.2** | **F8** | **Spline-following corridor solve, capture/missed states & measured sizes:** Measure depth/centring along `DepthWaypoint` Hermite spline; add capture radius + explicit `Missed` / `Disengaged` hysteresis states (stopping infinite-distance snaps like `0.42 m`); derive probe & opening sizes from `BodyProfileRegistry` / model bounds (keeping authored sizes as overrides). | Offline | M | `#19` | `corridor_penetration_physics` & `physics-test` pass with missed/disengaged hysteresis and body-profile-derived radii. |
| **W3.3** | **F9** | **Double contact & shared septum wall:** Requires `F2`. Combine two probes in one corridor into an effective radius, add probe-to-probe collision, and couple adjacent vaginal/anal corridors through a shared wall respecting `SEPTUM_MIN_REST_MM` (`20 mm`) / `SEPTUM_MIN_DILATED_MM` (`10 mm`). | Offline | M–L | `#19` | Multi-probe corridor tests verify combined dilation, probe separation, and septum floor preservation. |
| **W3.4** | **F10** | **Finger & tongue probes + universal prop grasp:** Add 3-joint finger IK chain (reusing grasp joint limits) and flexible tongue probe; run finger grasp for any held prop, not only inside corridor anchors. | Offline | M | `#19` | `ik` & `runner` tests verify fingertip/tongue corridor targeting and standalone prop finger wrap. |
| **W3.5** | **F13** | **Garment-gated corridors:** Let `GarmentSlot` / `GarmentState` block or attenuate corridors while covered and open them when `Displaced` / `Removed` (pairs with live `SetGarmentState` in Wave 5). | Offline | S–M | `#21` (`VS3`) | `MockBridge` test proves clothed slot blocks corridor lock and stripping/displacing opens it. |
| **W3.6** | **F14 (early)** | **Authorable stretch limit:** Replace hardcoded `1.45x` entry-radius stretch cap with an authorable `SocketSpec` / `BodyProfileSpec` parameter. *(Defer fluids, stick-slip, and non-circular cross-sections until Waves 1–5 land.)* | Offline | S | `#19` | Schema, linter, and `corridor.rs` tests validate custom stretch limits with `1.45x` default. |

---

### Wave 4 — Backlot C-ABI `v0.12` & Companion Body Framework Hooks *(Offline · M)*
*Implements the Backlot-side contract from [`docs/future/BODY_FRAMEWORK_BACKLOT_HANDOFF.md`](BODY_FRAMEWORK_BACKLOT_HANDOFF.md), aligned with Wave 2's N-actor keying (`F2`) and expanded `PostureState` (`F3`).*

| ID | Source | Task | Mode | Size | Acceptance Criteria |
| :--- | :--- | :--- | :---: | :---: | :--- |
| **W4.1** | Handoff §2.4 | **`backlot-plugin-abi` `v0.12` + C/C++ header parity:** Bump `ABI_MINOR = 12`; add zero-implicit-padding `#[repr(C)]` descriptors (`SocketPoseDesc`, `AppearanceSurfaceDesc`, `MicroSolveContext` with `INTERACT_FLAG_FOREPLAY_ONLY` & `PostureState`, `PreIkAlignmentHint`, `MicroSolveHookDesc`) and trailing `HostApiVTable` functions (`upsert_appearance_surface`, `clear_appearance_surface`, `register_micro_solve_hooks`). Sync hand-maintained `include/plugin_sdk.h`, `include/backlot_sdk.hpp`, `abi_parity.rs`, and `backlot-cli abi-check` / `conformance`. | Offline | S | Size/offset layout tests assert zero implicit padding; `abi_parity`, `abi-check`, and `conformance` pass; v0.11 plugins remain binary-compatible. |
| **W4.2** | Handoff §2.1 | **`BodyProfileRegistry` runtime surface & socket ingestion:** Add per-actor runtime appearance override storage (`DirectionalBodyMetricsMm`, `age_norm`, `garment_support`, up to 8 `SocketPoseDesc`) applied between ticks before `resolve_scene_actor_profiles`, invalidating the actor's LRU entry with clean fallback to 4-tier defaults on clear/absence. | Offline | S | `body_profile.rs` & `RuntimeHost<MockBridge>` tests confirm immediate clearance/socket update on upsert and clean fallback on clear. |
| **W4.3** | Handoff §2.2–2.3 | **Two-phase `MicroSolveHooks` & zero-alloc script-fiber dispatch:** Define pure-Rust `MicroSolveHooks` trait in `backlot-stage` (preserving T2 DAG isolation); wire `on_scene_intent` (scene/node/garment transitions), `on_pre_ik` (host-clamped `±40.0 mm`, `±0.21 rad` pitch + clamp telemetry warnings), and script-fiber `on_post_ik` (1-frame-lagged post-IK bones + current targets/telemetry -> `PostFacialAndHelper`). Dispatch via dedicated pre-sorted lock-free native slice wrapped in `enter_plugin_veh_scope` + `catch_unwind` + panic circuit breaker (zero FFI/dispatch heap allocations). | Offline | M | `RuntimeHost<MockBridge>` conformance test verifies ordering, `±40 mm`/`±0.21 rad` clamping, panic isolation, rollback on error, and zero allocations in the hot dispatch path. |
| **W4.4** | Handoff §6.1 | **Manifest foreplay/intent tags & `override_procedural_micro`:** Add explicit per-node interaction/foreplay intent flags and `override_procedural_micro: bool` to `NodeSpec` (`manifest.rs` + `schemas/manifest.schema.json`), plus `backlot-cli lint` validation. | Offline | S | Schema, linter, and `MicroSolveContext` derivation tests verify foreplay-only nodes never trigger penetration corridor lock. |

> **Companion `body-framework` Repository Scope (Separate Repo — Starts Anytime Against Wave 4 `MockBridge`):**
> - `body-profile`: OBody-style `.toml` preset library, continuous adult `age_norm: 0.0..=1.0` aging curves, orthogonal regional sliders + bounded jitter, deterministic contextual NPC distributor (`OnEntityCreated`), named/story NPC `preserve_head` overrides, Native-Mirror vs. OBody Override crowd modes.
> - `anatomy-solver`: Fixed 120 Hz chest-local gravity-projected breast springs (standing droop, supine lateral splay, prone forward hang), directional breast squish morphs, companion orifice extensions (`hip_spread` parting, `gape_residual`, `wetness`-scaled drag, `pelvic_clench`), velocity-tracked foley.
> - `backlot-adapter`: Native DLL implementing `plugin_query_info` / `plugin_init` against Backlot C-ABI `v0.12`, plus `body-lint` CLI and Blender preset sidecar exporter extending `tools/blender/build_studio_custom_bodies.py` / `backlot_body_kit.py`.

---

### Wave 5 — Live RAGE Visibility, Stubbed Actor Controls & Authoring (`F1`, `F7`, `F12`, `VS2`, `VS3`) *(Hybrid · M–L)*
*Makes soft tissue, garment states, expressions, and multi-actor authoring real in the live game.*

| ID | Audit Ref | Task | Mode | Size | Existing Epic | Acceptance Criteria |
| :--- | :---: | :--- | :---: | :---: | :--- | :--- |
| **W5.1** | **F1 (Phase A)** | **Bone-driven soft tissue on vanilla bodies (Decision 1):** Populate `backlot-native`'s empty helper-bone allow-list (`PH_*`, `MH_*`, `CLOTH_*`, `HAIR_*`, `TIER1_HELPER_BONE_SPEC` / `@role:aux.*`) and drive vanilla physics/helper bones from `DeformField` and `ActorSpringBoneRuntime` through `PostFacialAndHelper`. | Hybrid | M | `#20` (`VS2`) | Offline tests verify non-empty allow-list & bone write routing; Stage 2 RDR2 probe confirms visible helper-bone motion without skeleton shear. |
| **W5.2** | **F7** | **Replace 7 stubbed live actor controls (one by one):** Implement native calls where RDR2 exposes them, or report `SdkStatus::Unsupported` via v0.11 `query_capability`. Priority order: (1) playback rate, (2) facial expression (`crExpressions`), (3) `SetGarmentState` (unlocks `F13` live), (4) Euphoria stiffness, (5) Euphoria velocity handoff, (6) cloth colliders, (7) first-person head visibility. | Hybrid | S each | `#21`, `#22`, `#26` | Each control either dispatches a real RDR2 native or accurately reports `Unsupported` in `CapabilitySet`; zero silent recording stubs. |
| **W5.3** | **F1 (Phase B) / `VS2` & `VS3`** | **Native RAGE G-buffer deform, shader uniforms & `fiDevice` VFS:** Hook RAGE DX12 ped skinning / G-buffer submission to consume `global_deform_queue()` (`backlot_tier2_deform.hlsl` + `T2A` `CSMainMaterialFeedback`), add `grmShaderGroup` uniform overrides, and wire `BacklotFiDevice` mount + `BodySwapPlanner` / `npc_graft` streaming hooks. | Hybrid | L | `#20`, `#21`, `#25` | `VS2` / `T2A` / `VS3` move from `offline-only` to `wired-but-unverified` (then `live-verified` in Wave 6). |
| **W5.4** | **F12** | **Multi-actor & full-rig authoring pipeline:** Extend `import-motion` for finger tracks, facial tracks, root motion, multi-actor clips, and glTF input; update `tools/blender/backlot_export.py` to emit sockets/contact anchors/IK pins from Blender markers; export recorded props from Pose Composer. | Offline | M–L | `#27` (`T3`) | `import-motion` round-trip tests pass for 2+ actors with fingers, face, and root motion; Blender tests green. |

---

### Wave 6 — Automated Live QA & Committed `live-verified` Evidence *(Live RDR2 · S–M)*
*Turns wired fixes into committed, repeatable `live-verified` evidence (Decision 3).*

| ID | Source | Task | Mode | Size | Existing Epic | Acceptance Criteria |
| :--- | :--- | :--- | :---: | :---: | :--- | :--- |
| **W6.1** | Handoff §6 | **Automated showcase assertion in `backlot-cli live`:** Add a `live` subcommand (invoked by `live cycle`) that runs a named showcase scene and asserts against the native trace: prop attached, actors settled on anchors, no repeated re-pinning, and clean release on scene end. | Hybrid | S–M | `#11` | Fake-backend unit tests pass; `backlot-cli live cycle` emits machine-checked pass/fail JSON report. |
| **W6.2** | Audit P3 & Handoff | **Batched RDR2 Story Mode live QA pass:** Run `live cycle` + manual visual check for: (1) elbow-swivel wrist fix (`75f00d7`), (2) floss smoothness (`b179c7e`), (3) scene-hold with approach/root motion, (4) non-mouth corridor scene, (5) kneeling terrain adaptation, (6) direct touch & XPBD tethers, (7) Pose Composer capture, (8) Stage 2 helper-bone / `crSkeleton` bone-scale stability probe. | Live | S | `#11`, `#19`, `#23`–`#27` | All 8 items observed in RDR2 Story Mode with zero crashes or regressions. |
| **W6.3** | Decision 3 | **Commit evidence & promote roadmap labels:** Commit dated `live cycle` JSON reports and trimmed native traces under `docs/evidence/`, cite them in `docs/ROADMAP.md`, and promote only evidenced rows to `live-verified`. | Live | S | `#11`, `#19`–`#27` | Every `live-verified` row in `docs/ROADMAP.md` cites a committed artifact in `docs/evidence/`. |

---

## 3. GitHub Epics Map (Live)

Tracked on GitHub alongside existing open issues `#6`–`#8`, `#11`–`#12`, and `#19`–`#27`:

| GitHub Epic | Covers | Maps To Existing Issues |
| :--- | :--- | :--- |
| **[#28](https://github.com/fallenclocks/backlot/issues/28) — Wave 0–1: Green Linux CI, Doc Drift & P0 Clip Playback Fixes (`D1`–`D4`)** | Wave 0 (`W0.1`–`W0.3`) + Wave 1 (`W1.1`–`W1.4`) | Standalone P0 tracker |
| **[#29](https://github.com/fallenclocks/backlot/issues/29) — Wave 2–3: N-Actor Staging, Non-Standing Postures, Live IK & Spline Corridors (`F2`–`F6`, `F8`–`F11`, `F13`)** | Wave 2 (`W2.1`–`W2.5`) + Wave 3 (`W3.1`–`W3.6`) | Feeds into `#19` (`VS1`), `#21` (`VS3`), `#23` (`T1A`), `#24` (`T1B`) |
| **[#30](https://github.com/fallenclocks/backlot/issues/30) — Wave 4: Companion Body Framework C-ABI `v0.12` & Two-Phase Micro-Solver Hooks** | Wave 4 (`W4.1`–`W4.4`) | New ABI/SDK epic (unblocks external `body-framework` repo) |
| **[#31](https://github.com/fallenclocks/backlot/issues/31) — Wave 5–6: Vanilla Helper-Bone Soft Tissue, Stub Elimination, Multi-Actor Authoring & Live Evidence (`F1`, `F7`, `F12`)** | Wave 5 (`W5.1`–`W5.4`) + Wave 6 (`W6.1`–`W6.3`) | Feeds into `#11`, `#20` (`VS2`), `#21` (`VS3`), `#22` (`VS4`), `#25` (`T2A`), `#26` (`T2B`), `#27` (`T3`) |
