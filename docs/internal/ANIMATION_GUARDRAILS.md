# Backlot Animation & Ecosystem Go-Back Audit Checklist

> **Mode:** Post-Implementation **Go-Back / Hardening Pass** (run after Phases 1–5 of [`ANIMATION_ARCHITECTURE_HANDOFF.md`](ANIMATION_ARCHITECTURE_HANDOFF.md) land, or between phases as a gate).  
> **Goal:** Audit everything just built against real RAGE 8/9 engine constraints, multi-mod composability, arbitrary actor scaling/proportions, thorough testing, zero-drift documentation, and community adoption ergonomics.

---

## Pass 1: Live RAGE `crSkeleton` & Engine Hook Audit (`rdr2_testbed`)

Verify assumptions made in `MockBridge` against a real Windows RAGE process before locking APIs:

- [ ] **Post-Anim / Pre-Skinning Hook Timing:** Confirm `crSkeleton` bone writes run *after* RAGE worker-thread animation jobs finish and *before* skinning matrices upload to the GPU (never silently overwritten on the same frame).
- [ ] **Object-Matrix Propagation:** Confirm local-to-object (`m_ObjectMtx`) propagation runs cleanly after Backlot writes local bone transforms, without breaking native cloth/hair (`PH_*`) chains or culling/shadow bounds.
- [ ] **Facial & Helper Bone Pass Ordering:** Verify whether `FACIAL_*` and `MH_*` bones evaluate in a separate post-body pass; ensure `[[contact_drivers]]` and `spring_bones.rs` execute *after* native facial updates.
- [ ] **Root Motion & Entity Matrix Reconciliation:** Verify Motion Warping and `SKEL_ROOT` / pelvis shifts reconcile cleanly with the ped's world transform and physics capsule without camera jitter.
- [ ] **Live Smoke Gate:** Move one limb bone + `FACIAL_jaw` cleanly on a live RDR2 ped for 60+ seconds with native hair/cloth simulating, zero flicker, and clean teardown on scene abort.

---

## Pass 2: Rig-Topology Generality & Actor Scaling Audit

### 2.1 No Hardcoded Biped Assumptions in New Solvers
- [ ] Audit `inertialize.rs`, `pose_match.rs`, `corridor.rs`, `local_sdf.rs`, and `spring_bones.rs` to ensure they operate on generic bone-ID slices + parent-index tables (`RigProfile`), not hardcoded biped bone enums (`SKEL_Pelvis`, `LimbSlot`).
- [ ] Confirm future RDR2 horses/animals/wagons and GTA VI creatures/vehicles/articulated props can reuse every solver via data profiles alone.

### 2.2 Actor Scaling & Extreme Proportion Handling
- [ ] **Never Uniformly Scale Meshes:** Verify Backlot *never* mutates an actor's uniform mesh scale to force alignment (which breaks RAGE cloth physics, Euphoria inertia, and prop/weapon grips). Alignment must always come from Multi-Chain Spine/Neck/Pelvis IK + Foot Grounding + `CorridorAlign`.
- [ ] **Live Rest-Bone Metric Derivation:** Verify `SkeletonMetrics` (pelvis height, spine span, upper/lower limb lengths, heel offset, regional depths) is derived dynamically from live `crSkeleton` bone transforms when external height/body-morph mods are active—never relying solely on static archetype lookup tables.
- [ ] **Scale-Proportional Root & Pelvis Motion:** Confirm `.bclip` tracks remain rotation-only on child chains and that rest-relative `SKEL_Pelvis` translations scale proportionally by `actor_pelvis_height / ref_pelvis_height` so 0.85× and 1.15× scaled actors kneel, crouch, and move proportionally to their own leg lengths.
- [ ] **Scale-Aware Corridors & SDFs:** Confirm `Corridor` `max_depth_m`/`entry_radius_m` and `.bsdf` local grids respect the parent bone's live scale factor (for externally scaled or morphed peds) and that `AlignmentNudgeStore` keys stay quantized on live `SkeletonHash` (`5 mm` buckets + `heel_offset_mm`).

---

## Pass 3: Multi-Mod Composability & First-Person Camera Audit

### 3.1 Deterministic Pose Layer Stack
- [ ] Confirm `pose_eval.rs` executes a single deterministic, priority-ordered Pose Layer Stack so multiple mods never fight over `crSkeleton`:
  1. Base RAGE pose / Active Scene `.bclip` (`FullBodyScene` lease) + Spring Inertializer
  2. Conditional additive layers (`[[anim_layers]]` — limping, fatigue, breathing, weight)
  3. Multi-Chain Spine/Neck/Limb IK + `CorridorAlign` + Local SDF / Body-Proxy bidirectional push-out
  4. `[[contact_drivers]]` + `spring_bones.rs` (unmasked secondary/facial/anatomical bones)
  5. Sub-scoped Gaze & Facial arbitration (`EyesGaze`, `MouthAudio`, `MouthContact`) so e.g. an active oral/grapple corridor cleanly overrides AI-NPC lip-sync while eye gaze still composites.
- [ ] Confirm **zero per-frame heap allocations** in the hot pose-evaluation path (pre-allocated scratch buffers per active scene slot).

### 3.2 First-Person Mode & Stabilized Head Camera
- [ ] Verify a built-in **First-Person Stabilizer** mode tracks `SKEL_Head` position through a low-pass horizon filter (attenuating rapid pitch/roll jolts from strikes, grapples, or rhythmic loops).
- [ ] Verify clamped **free-look** (`±60°` yaw / `±40°` pitch) blends smoothly while Backlot drives the body, plus a clean `GameBridge` toggle for local player head visibility / near-clip avoidance.

---

## Pass 4: Comprehensive Testing & Regression Audit

Go back and verify every new subsystem has automated coverage at all four tiers:

- [ ] **Tier 1 — Unit & Math Invariant Tests (`cargo test --workspace`):**
  - Framerate independence tests (`30 Hz`, `60 Hz`, `120 Hz`, variable hitching `dt`) for `inertialize.rs` and `spring_bones.rs`.
  - Synthetic non-biped rig test (e.g., 4-bone creature tail/spine + 3-bone articulated prop) for every new solver.
  - NaN / infinity / zero-length-bone / degenerate-pose fuzz tests ensuring solvers fail safe with zero panics.
  - `.bclip` v1 binary compatibility & legacy `manifest.toml` deserialization regression tests (`#[serde(default)]` on all new fields).
  - Multi-mod composition test (Base Scene + Additive Layer + Corridor + Contact Driver + Spring Bone + Eye Gaze simultaneously).
  - First-person horizon stabilizer test (`±15°` @ `4 Hz` pitch oscillation attenuated cleanly).
- [ ] **Tier 2 — Expanded 5-Build 3D Stress Matrix (`backlot-cli audit`):**
  - Sweep extreme actor scale & proportion pairs (`5'0" Skinny` ↔ `6'5" Heavy`, plus `0.85×` / `1.15×` external scale overrides) across standing, kneeling, seated, prone, wall, and vehicle-hood anchors.
  - Assert `< 5 mm` target error on active 6-DoF effectors, `0` swing-twist joint-limit or pole-flip violations, strict `[min_depth_m, max_depth_m]` corridor clamping, and valid `.bsdf` trilinear distance/normal round-trips.
  - Verify `GarmentState` thickness padding (`garment_thickness_mm`) pushes hand pins cleanly onto heavy outerwear surfaces without torso penetration.
- [ ] **Tier 3 — Deterministic Trace & ABI Conformance (`backlot-cli diff`, `conformance`):**
  - Golden `.trace.jsonl` regression diffs covering approach → capture motion warp → inertialized entry → node switch → garment state swap → clean exit / emergency combat abort (verifying exact appearance restoration).
  - C-ABI forward-compatibility & Lua sandbox budget/rollback checks for all newly exposed `host.*` functions (`jump_to_node` options, `set_scene_phase_warp`, `get_contact_telemetry`, `set_garment_state`, `set_spring_bone_scale`).
- [ ] **Tier 4 — Boot & In-Game Diagnostic Self-Test (`boot_selftest.json` / `backlot_selftest`):**
  - Verify `< 5 ms` automatic startup self-test covers new subsystems and cleanly quarantines broken packs without crashing the host game.

---

## Pass 5: Zero-Drift Documentation & Schema Sync Audit

Go back and ensure human docs, AI docs, and schemas are 100% synchronized with the code:

- [ ] **Schemas & Type Stubs:** Update `schemas/manifest.schema.json` and `types/backlot.lua` (`---@meta`) for `SocketKind`, `CorridorAlign`, `entry_match`, `contact_drivers`, `spring_bones`, `garment_states`, `content_rating`, and every new `host.*` API / hook event.
- [ ] **Reference & Guides:** Update `docs/lua-api-reference.md`, `docs/BLENDER_RIG_SPEC.md`, `docs/animator-guide.md`, `docs/plugin-sdk-guide.md`, and `docs/ROADMAP.md` (checkboxes + baseline commit + test counts).
- [ ] **AI Context Bundles:** Regenerate `docs/llms.txt` and `docs/llms-full.txt`, and verify CI zero-drift parity tests pass.
- [ ] **Executable Genre Cookbooks:** Ensure CI-tested cookbook vertical slices exist for:
  1. Dynamic Melee / Grappling (Corridor + Inertializer + Euphoria handoff)
  2. Close-Contact / Adult Interaction (Corridor + Contact Drivers + Phase Warp + Garment State + Snapshot/Restore)
  3. Body / Wardrobe Override Pack (20-line data-only TOML + `.bsdf` bake guide)
  4. Far-Actor Rendezvous + Approach Fallback (`on_approach_failed`)

---

## Pass 6: Ecosystem Adoption & Creator Onboarding Audit

Check that Backlot optimizes for **lowest time-to-first-working-mod** across animators, developers, and end users:

- [ ] **Golden Starter `.blend` Kit:** Ship a single ready-to-animate `.blend` file (`rage9_biped_v1`, `-Y` forward, `1.0` m scale, pre-wired example `Point`/`Corridor`/`Chain` sockets, and 1-click Export & Preview in Live Studio).
- [ ] **Live Visual Tuning & Round-Trip Export:** Verify Live Studio / ImGui renders debug wireframes for socket frames, corridor cylinders (`entry_radius_m` / `max_depth_m`), SDF slices, and spring/nudge sliders—with **1-click save back to TOML / Blender** (`Import Studio Nudges`).
- [ ] **Animation Migration / Import Ergonomics:** Provide a clean Blender / CLI import path for existing FBX / BVH / Mixamo / community RAGE `.ycd` clips into `.bclip` + `manifest.toml` so established animators can port libraries in minutes instead of starting from scratch.
- [ ] **20-Line Body & Wardrobe Compatibility Guide:** Publish a dead-simple standalone guide showing body-mesh and clothing-pack authors how to ship a zero-code override pack (`[sockets.*]`, `[garment_states.*]`, optional `.bsdf`) that instantly unlocks compatibility with *every* Backlot animation pack.
- [ ] **Drop-In AI Coding Skill:** Bundle an up-to-date creator skill (`.agents/skills/` + Cursor/Claude rules) inside `Backlot-Creator-SDK` pointing at `types/backlot.lua`, `docs/llms-full.txt`, and `backlot-cli lint --format json` so modders using AI assistants generate valid packs/plugins on the first try.
- [ ] **Neutral Taxonomy & Player Trust:**
  - Verify all core engine identifiers remain strictly neutral (`corridor`, `probe`, `surface_patch`, `garment_state`, `contact_telemetry`).
  - Support optional `content_rating = "sfw" | "mature"` and `categories = [...]` metadata in `manifest.toml` so players can filter categories cleanly in the Pause Menu and ambient `actor-sim`.
  - Verify 1-click Vortex/MO2/FOMOD packaging, zero base-game file overwrites, strict single-player fail-closed anti-cheat gating, and clear per-pack quarantine diagnostics when a third-party pack has an error.

---

## Pass 7: Tooling Split — In-Game Creator Overlay vs. Remote DevTools Studio

Stop expanding `studio.rs` / `studio_ui.html` as an offline 3D RAGE game simulator (faking weather, wanted levels, witnesses, or complex 3D capsule rendering in JS). Divide creator tooling cleanly by where each tool delivers real ground truth:

### 7.1 Freeze Offline 3D Sim Expansion in Browser Studio
- [ ] **Do NOT add new RAGE gameplay/world emulation** (weather, wanted, witness simulation, or custom WebGL/Canvas 3D mesh renderers) to `crates/backlot-cli/src/studio.rs` / `studio_ui.html` for new animation phases.
- [ ] Keep offline `backlot-cli audit` headless math + 2D SVG contact sheets as the CI/macOS validation path, and let offline Browser Studio act strictly as a **Pack Linter, Graph/Rule Editor, and Audit Report Viewer** (pass/fail build matrices, error tables, SVG sheets).

### 7.2 Move Visual & Spatial Debugging Into the In-Game ImGui Overlay (`Backlot.asi` / `hudhook`)
- [ ] Keep the in-game ImGui Creator Overlay **compact and tactile** (zero giant log tables), focused exclusively on live ground-truth manipulation against real RAGE meshes, clothing, lighting, and Euphoria:
  - 3D world-space debug wireframes for active `[sockets.*]`, `Corridor` axes/radii/depth cylinders, and IK pins.
  - Timeline scrubber (`pause`, `step`, `playback_rate`, `phase_warp`, `jump_to_node`).
  - Live tuning sliders for alignment nudges, `spring_bones` frequency/damping, `[[contact_drivers]]` weights, and `GarmentState` testing (`Worn / Open / Displaced / Removed`).
  - First-Person stabilizer toggle, 1-click **Hot-Reload Pack**, and 1-click **Save Nudges** (round-trippable back to TOML / Blender).

### 7.3 Evolve Browser Studio (`127.0.0.1:7878`) Into Second-Monitor Remote DevTools
- [ ] Build on the existing `StudioIpcRequest` / `StudioIpcResponse` localhost bridge so modders can keep Browser Studio open on a second monitor while the game runs fullscreen:
  - **Live Scene & Layer Debugger:** Real-time node/transition graph highlighting, click-to-jump testing, `EntityLeaseRegistry` ownership table, and `ActorLayerEvalTrace` (*"why didn't my animation play?"*).
  - **Live Telemetry & Profiler Dashboard:** Real-time sparklines for `CorridorContactTelemetry` (`depth_m`, `radial_strain`, `axial_velocity_mps`), IK error mm, and per-plugin µs frame budgets.
  - **Searchable Live RAGE Asset & RE Browser:** Filterable views for Stage 8 runtime dumpers (`crSkeletonData` bones, anim dicts, native hashes, entity pools, struct-diff probes).
  - **Visual Manifest Workbench:** Edit `manifest.toml` graphs, `[sockets.*]`, `[[contact_drivers]]`, `[[anim_layers]]`, and `[garment_states.*]` with instant lint feedback and live hot-reload straight into the running game.

