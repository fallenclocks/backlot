# Architecture & Handoff Blueprint: Next-Gen Multi-Actor Scene & Simulation Framework

> **Status:** High-Level Design & Research Complete (Pre-Implementation)  
> **Intended Audience:** Lead Architect / Higher-Reasoning Model for design verification, edge-case auditing, and Phase 1 task-plan generation.  
> **Constraint:** No application code or `Cargo.toml` files have been generated yet.

---

## 1. Executive Summary & Locked-In Design Goals

We are designing an extensible, update-resilient, zero-allocation **Rust** behavioral and procedural-animation framework targeting **Grand Theft Auto VI (RAGE 9)** upon its official PC release, while remaining modular enough to develop and verify today via a **headless `MockBridge` test harness** (and optionally **RDR2 / RAGE 8** on Windows DX12 later).

### Locked-In Product Decisions
1. **Multiplayer-Ready Serialization:** Single-player first (`.asi`), but all scene IDs, clip hashes, actor seeds, and state snapshots must be deterministic and `serde`-serializable so future multiplayer/co-op replication can be layered on without rewriting core state machines.
2. **Full Ambient World Simulation (`actor-sim`):** In the endgame, NPCs around the player live and autonomously initiate/join/abort scenes based on personality traits, dynamic meters, and environmental context.
3. **Focused High-Fidelity Scale (1–10 Concurrent Active Scenes):** Maximize animation fidelity (Two-Bone IK contact pins, hair/cloth preservation, continuous Euphoria weights, gaze/micro-expressions) for the **1–10** closest/highest-priority active scenes, while tracking broader ambient NPCs at `~1Hz` using a tiered LOD model.
4. **Drop-In + Linted Ecosystem Distribution:** Use zero-config `/packs` and `/plugins` folders (compatible with manual installs and mod managers like Vortex) paired with optional SemVer dependency/conflict metadata in `manifest.toml`, validated at load time by a CLI and in-game Manifest Linter.
5. **Multi-Language Extensibility from Day One:** Expose a versioned C-ABI (`extern "C"`) in `plugin-sdk` unlocking **Rust, C++, and C# (P/Invoke)**, plus an official embedded **Lua 5.4 (`mlua`)** adapter layered on top of `plugin-sdk` for rapid gameplay scripting.

---

## 2. External Research & Ecosystem Rationale

### 2.1 Why RAGE 9 Demands Procedural Layering (Not Full-Body Clip Overrides)
- **RAGE Evolution:** GTA V (RAGE 7) relied heavily on pre-authored animation loops, whereas RDR2 (RAGE 8) introduced surface-dependent physics and deeper Euphoria/NaturalMotion (`nm`) blending ([Reddit RAGE overview](https://www.reddit.com/r/GTA6/comments/1rj584w/better_understanding_the_role_rs_game_engine/), [RAGE natives](https://cdn.rage.mp/public/natives/)). RAGE 9 in GTA VI shifts further toward **data- and context-driven procedural locomotion**, multi-threaded world simulation, and NPC experience/memory tracking ([Seeking Alpha](https://seekingalpha.com/article/4925608-take-two-interactive-after-november-19th-the-gaming-world-wont-be-the-same), [NextLevelGameArt RAGE breakdown](https://www.youtube.com/watch?v=WVi_SEcyPqM)).
- **Euphoria & Dynamic Pose Targets:** Take-Two patents and technical analyses indicate continuous dynamic pose recomputation and modular motion "building blocks" rather than rigid full-body trees ([Reddit Take-Two patent breakdown](https://www.reddit.com/r/GTA6/comments/17ir01l/this_taketwo_patent_about_gta_6_hints_towards/), [Medium RAGE physics analysis](https://medium.com/ai-advances/gta-6-spoilers-the-most-ambitious-game-ever-made-doesnt-need-ai-to-think-06c816fe3096), [SMBtech Euphoria breakdown](https://smbtech.au/news/vfx-experts-corridor-crew-explain-why-gta-6s-graphics-are-revolutionary/)).
- **Framework Requirement:** `GameBridge` must support **bone-masked additive playback**, **Two-Bone IK contact pins** (for height/proportion retargeting), **continuous Euphoria muscle/stiffness weights** (not just binary toggles), and **locomotion blend hints** (velocity/posture entry & exit curves).
- **Note on Unofficial GTA 6 PC Ports:** Unofficial leaked Xbox-to-PC builds (e.g., CGBJ/Leonida) are subject to Take-Two DMCA takedowns and malware warnings ([PCMag](https://www.pcmag.com/news/gta-6-pc-modders-test-multiplayer-with-vehicle-syncing-proximity-chat), [OpenCritic](https://opencritic.com/news/40445/cgbj-gta-6-pc-project-goes-public-then-disappears-minutes-later)). All Phase 1 development targets the headless `MockBridge` rather than unofficial binaries.

### 2.2 Lessons from Skyrim & GTA Modding Ecosystems
- **Avoid Centralized Patchers (FNIS) & Global File Overwrites:** Adopt the [Open Animation Replacer (OAR)](https://www.reddit.com/r/skyrimmods/comments/1j7h6xf/most_significant_mods_in_skyrims_modding_history/) model—drop-in `/packs` folders evaluated at runtime with zero `.ymt` overwrites ([FNIS/Nemesis/Pandora comparison](https://www.reddit.com/r/skyrimmods/comments/1dci79g/fnis_or_nemesis_or_pandora_behavior/)).
- **Decouple Offsets from Mod Logic:** Mirror [Address Library for SKSE Plugins](https://tes-mods.fandom.com/wiki/Address_Library_for_SKSE_Plugins) via `mem-scanner` AoB fallback chains + PE timestamp caching so game updates don't break downstream plugins ([SKSE update guide](https://www.reddit.com/r/skyrimmods/comments/1wojgmr/my_guide_to_fixing_your_skse_and_address_library/)).
- **Avoid VM Polling Loops:** Move simulation and condition checks into native Rust rather than polling script VMs ([Nexus Forums](https://forums.nexusmods.com/topic/13527051-returning-to-skyrim-after-many-years-first-steps-in-a-modding-journey-requesting-help/)).
- **Language Adoption:** Single-player GTA modding favors **C#** (`ScriptHookVDotNet`) and **C++** (`ScriptHookV`), while FiveM/RedM multiplayer favors **Lua 5.4** ([ModdingCommunity GTA V 2026 Guide](https://moddingcommunity.com/blog/how-to-install-mods-in-gta-v), [LemonUI](https://github.com/LemonUIbyLemon)). Supporting C-ABI + an embedded Lua adapter covers both audiences.

---

## 3. Verified Rust Crate Stack (November 2026)

| Workspace Role | Crate & Verified Version | Rationale & Caveats |
| :--- | :--- | :--- |
| **PE Parsing** | [`pelite` 0.10.0](https://docs.rs/pelite/latest/pelite/pattern/) | PE header/timestamp extraction + relative jump/pointer pattern matching. |
| **AoB Scanning** | [`pe-sigscan` 0.4.0](https://crates.io/crates/pe-sigscan) | SIMD (`memchr`) IDA-style wildcard scanning, `resolve_rel32`, `count_in_section` uniqueness checks. |
| **Overlay Hooking** | [`hudhook` 0.9.3](https://crates.io/crates/hudhook) + [`imgui` 0.12.0](https://docs.rs/crate/imgui/latest) | Supports DX9, DX11, DX12, OpenGL 3. **Does not support Vulkan.** |
| **Vulkan Fallback** | [`retour` 0.3.1](https://crates.io/crates/retour) + [`dear-imgui-rs` 0.23.0](https://crates.io/crates/dear-imgui-rs) | Required only if RDR2 Vulkan overlay support is added later (`dear-imgui-ash` + `vkQueuePresentKHR`; MSRV 1.95+). |
| **SPSC Ring Buffer** | [`rtrb` 0.4.1](https://crates.io/crates/rtrb) or [`ringbuf` 0.6.0](https://crates.io/crates/ringbuf) | Wait-free, zero runtime allocations after init; `ringbuf` adds `pop_iter` batch draining & `StaticRb`. |
| **Arenas & Cache** | [`slotmap` 1.1.1](https://crates.io/crates/slotmap/1.1.1) + [`lru` 0.19.2](https://crates.io/crates/lru) | O(1) generational scene pools and O(1) `ActorProfile` LRU eviction. |
| **String Interning** | [`ustr-fxhash`](https://crates.io/crates/ustr-fxhash) or [`lasso` 0.7.3](https://crates.io/crates/lasso) | `ustr` provides `\0`-terminated strings for zero-copy C-ABI; `lasso` offers `ThreadedRodeo` + `serde`. |
| **Math & Config** | [`glam` 0.34.2](https://crates.io/crates/glam), [`toml` 1.2.2](https://crates.io/crates/toml), [`serde` 1.0.229](https://crates.io/crates/serde) | Convert `glam` 16-byte SIMD types (`Vec3A`/`Affine3A`) to `[f32; 3]`/`[f32; 4]` PODs at FFI boundaries. |
| **Hot-Reload** | [`notify`](https://crates.io/crates/notify) (`notify-debouncer-mini`) | Windows `ReadDirectoryChangesW` (MSRV 1.91); debouncing prevents mid-write parse failures. |

---

## 4. Refined Acyclic 7-Crate Architecture

To eliminate circular dependencies between `scene-core`, `actor-sim`, and `plugin-sdk`, enforce a strict **Directed Acyclic Graph (DAG)** with `asi-loader` (and the headless CLI/test runner) acting as the composition root:

1. **`mem-scanner`** (Windows PE & AoB tooling; offline slice-testing supported)
2. **`engine-bridge`** (Leaf shared types + `GameBridge` trait + SPSC `CommandQueue` + double-buffered `WorldSnapshot` + `MockBridge` feature)
3. **`rage-backend`** -> depends on `engine-bridge`, `mem-scanner` (isolates all `unsafe` RAGE 8/9 FFI)
4. **`scene-core`** -> depends on `engine-bridge` (directed transition graphs, `ManifestSnapshot`, alignment cache, pack discovery/linting; defines `TransitionCondition` / `ActorContextView` traits)
5. **`actor-sim`** -> depends on `scene-core`, `engine-bridge` (implements `ActorContextView`; `1Hz` ambient LOD rings, LRU `ActorProfile` registry, autonomous scene initiation & interruption)
6. **`plugin-sdk`** -> depends on `engine-bridge`, `scene-core`, `actor-sim` (versioned `extern "C"` ABI with `api_version` + `struct_size`, opaque handles, `sdk_free_*` allocator table, plus `mlua` Lua 5.4 adapter)
7. **`asi-loader`** -> runtime composition root (`cdylib` `.asi` with `panic = "abort"`, `catch_unwind` at every FFI boundary, `hudhook` ImGui Creator Studio, `notify` hot-reload watcher)
8. **`scene-cli`** -> dev/creator tooling binary crate (hosts `scene-lint` manifest validator, headless `MockBridge` simulator, and `plugin-sdk` conformance runner, keeping `asi-loader` strictly focused on the runtime DLL)

### Critical Architectural Invariants
- **Two-Path Engine Bridge:**
  - *Sim → Engine:* Wait-free SPSC ring buffer drained strictly on the host game's main simulation tick.
  - *Engine → Sim:* Double-buffered `WorldSnapshot` populated once per tick so `actor-sim` and `scene-core` read actor transforms, ground normals, and witness/wanted state with zero locks or blocking round-trips.
- **Generational Hot-Reload:** `notify` parses and lints updated `manifest.toml` files off-thread into a new `ManifestSnapshot`, then swaps atomically between ticks. Active scenes finish or gracefully cross-fade out on their previous generation while diffing animation refcounts.
- **Multiplayer-Safe Identity:** Separate internal `SlotMap` keys (process-local) from deterministic `SceneInstanceId`, `ActorSeed`, and `u64` clip/node hashes so state deltas remain `serde`-serializable.
- **Sidecar Save/Load Persistence:** Persist `actor-sim` NPC memory (`familiarity`, `trust`, `grudge`) and `CustomMeter` state to sidecar `bincode`/JSON files synchronized with native game save/load hooks (never modifying GTA's native save format).
- **Priority-Ordered Plugin Hook Chain:** Dispatch input overrides, L2 prompt extensions, and lifecycle hooks through a priority-ordered chain where each plugin returns `HookResult::Handled` (stop propagation) or `HookResult::PassThrough` (continue—default for additive UI/radial menu registration).
- **Event-Driven Lua (`mlua`) Guardrails:** Restrict Lua plugins strictly to event callbacks (scene lifecycle, input hooks, `1Hz` ticks—never per-frame polling) enforced by instruction-count and memory budgets.

### 4B. Modular Scene Scope, Spatial/Height Alignment & HUD Layer
1. **Content-Agnostic N-Actor Scenes (`scene-core`):**
   - Support 1-actor (solo), 2-actor, and N-actor (group) scenes via named role slots (`RoleSpec` with skeleton/archetype tags) rather than hardcoded two-actor pairs.
   - Combine bone-masked additive layers, spatial anchor tags (`open_ground`, `wall`, `seat`, `bed`, `vehicle_hood`, `vehicle_interior`), Two-Bone IK contact pins, and generic node keyframes (`prop_attach`, `variation_swap`, `audio_cue`, `euphoria_weight`) so any category—choreographed combat/grappling, synchronized dancing, vehicle interactions, or custom narrative/social packs—builds on the exact same primitives.
2. **Dynamic Surface & Height-Delta Alignment (e.g., 5'0" vs. 6'5" Actors):**
   - **Never Uniformly Scale Meshes:** Preserve authentic proportions and cloth/Euphoria physics; measure live skeleton metrics (`pelvis_height`, `shoulder_height`, `arm_span`) from `WorldSnapshot` to derive a `SkeletonHash`.
   - **Contact-Anchor & Knee/Pelvis Compensation:** Pin feet to raycasted ground (or snap hips/hands to resolved surface geometry like a vehicle hood's bounding box/raycast), apply subtle natural knee-flex/pelvis-drop compensation on the taller actor within joint limits, aim head/eye gaze at the partner's `Head` bone, and drive limb endpoints with Two-Bone IK contact pins (`IK_Hand -> Partner.Spine3`).
   - **Proportion-Pair Caching:** Cache user-tweaked offset deltas in `scene-core` keyed by `(AnimID, ActorASkeletonHash, ActorBSkeletonHash)` so edge-case body pairs only need adjustment once.
3. **Native Extensible NPC Status & Desire Channels (`actor-sim`):**
   - Alongside core traits and meters (`stamina`, `comfort`, `stress`, `engagement`, `familiarity`), provide a native `CustomMeter` / `StatusTag` registry keyed by interned `Ustr` IDs with optional decay/regen rates and timed modifiers.
   - Enables third-party plugins (e.g., Skyrim-style needs, desires, injury, or reputation mods) to attach and query persistent NPC statuses in native Rust without script polling.
4. **Declarative HUD & UI Extension Layer (Follow-Up Core Module):**
   - Expose a lightweight UI/HUD API through `plugin-sdk` backed by `hudhook` (custom ImGui status bars, interaction prompts, radial menus, NPC inspectors) and future `rage-backend` Scaleform/HUD hooks (hiding, repositioning, or reskinning native HUD elements) so plugins never need to hook DirectX individually.
5. **Expanded Creator Tooling & Post-MVP Modder Docs:**
   - Include an in-game **Native Asset & Bone Explorer** (clip dictionaries, bone names, ped/prop hashes) and **Deterministic Event Replay** (record/replay `WorldSnapshot` + `SceneEvent` streams in `MockBridge`) alongside the Creator Studio timeline scrubber and Blender auto-exporter.
   - Once the core & `MockBridge` are working, ship full modder documentation (`/docs/animator-guide.md`, `/docs/plugin-sdk-guide.md`) and runnable starter examples (`/templates/sample-anim-pack`, `/templates/sample-plugin-{rust,cpp,csharp,lua}`).

### 4C. Critical Engine Edge Cases & Complementary Approaches
- **Selective Collision & AI Suppression:** Pairwise ped-to-ped capsule collision suppression (`SET_ENTITY_NO_COLLISION_ENTITY`) between active scene participants while preserving world/vehicle collisions and locking out ambient ped AI interference.
- **Guaranteed State Restoration:** Snapshot each actor's pre-scene outfit, props, and weapons before any `variation_swap` so `on_scene_end` and `on_scene_interrupted` restore exact state—even on emergency combat/wanted aborts.
- **Camera Framing & Tight-Space Clipping:** Optional camera collision/framing hints and free-cam/orbit overrides for tight interiors, walls, and vehicle hoods without hijacking normal player control.
- **Decoupled Facial, Gaze & Audio Tracks:** Independent additive channels for micro-expressions, eye-gaze, breathing, and tempo/audio cues.
- **Spatial Anchor Reservation:** Track claimed benches, beds, and vehicle hoods in `WorldSnapshot` so ambient `actor-sim` pairs don't collide over the same prop.
- **Complementary Motion Approaches:** Support inertialized cross-fades / motion warping (reducing $N^2$ transition clips), parametric additive intensity layers driven by `actor-sim` meters, and continuous Euphoria stiffness weights for physical perturbation/recovery in combat and moving-vehicle scenes.

### 4D. Plugin-Driven Triggers, Input Hooks & Combat/Interaction Primitives
- **Trigger-Agnostic Core:** `scene-core` never hardcodes a single UI or trigger mechanic. Instead, `engine-bridge` and `plugin-sdk` expose:
  - **Target & Focus Queries (`WorldSnapshot`):** Current L2/lock-on focused NPC, nearby surfaces/vehicles, and player combat/stance state.
  - **Input & Prompt Interception:** Hooks for melee/attack input overrides (allowing custom martial-arts plugins to replace standard attacks), custom radial-wheel options, and extending GTA's native L2 target-focus prompt with extra scene actions.
  - **Combat & Branching Primitives (`scene-core`):** Optional `HitWindow`, `ParryWindow`, and input-driven edge transitions so plugins can build either paired cinematic takedowns or directional martial-arts combos.
  - **Opt-In `actor-sim` Gating & Consequences:** Expose `evaluate_interaction(...)` and `record_outcome(...)` as callable SDK APIs so plugins can either respect NPC consent/witness/memory checks or bypass them for sandbox play.

### 4E. Native-First World-System Integration ("Extend, Don't Replace")
- **Delegate to Native RAGE Systems First:** Never force-spawn police or re-implement native dispatch/pursuit AI. When `actor-sim` detects a witness observing a flagged scene (`public_disturbance`, `combat_assault`) in a public zone, it triggers native witness behaviors (e.g., phone-call reporting or alertness events) and lets GTA's native Wanted/Heat and law-enforcement dispatch handle investigation and pursuit organically.
- **Native Scenarios & Ambient Reactions:** Use native RAGE scenarios/Euphoria (`nm` reactions, phone-recording, crowd gathering, fleeing) for bystander responses, reserving custom `scene-core` overrides for behaviors the base game lacks.
- **Additional World-Hook Surfaces (`engine-bridge` & `plugin-sdk`):**
  - **Vehicles & Traffic:** Door locking, hazard/engine state, interior/hood anchoring, and native traffic yielding/honking.
  - **Weather, Time & Venue Context:** Expose time-of-day, weather, and venue/interior tags in `WorldSnapshot` to weight `actor-sim` decisions naturally.
  - **Music / Beat Sync:** Expose nearby radio/club audio tempo state for rhythm-synced dancing and emotes.
  - **Health, Stamina & Economy:** Expose `damage_event`, `stamina_delta`, and `currency_event` hooks so plugins can tie into GTA's native player/ped stats and cash.

### 4F. Scope Boundary: Body/Appearance Tooling vs. Scaling Test Hooks
- **Separate Project for End-User Character Editing:** Full body-morphing, age sliders, and custom clothing-mesh editors remain out of scope (handled by dedicated appearance mods) so `scene-core` stays decoupled from `.ydd`/`.ymt` asset pipelines.
- **Built-In Integration & Test Hooks:**
  - `WorldSnapshot` reads live skeleton proportions (`SkeletonHash`) from any external body mod automatically, and `plugin-sdk` exposes appearance/variation hooks for wardrobe coordination.
  - `MockBridge` (headless CI) and `asi-loader`'s Creator Studio include **debug skeleton-proportion overrides** (e.g., simulating 5'0" vs. 6'5" rigs) specifically to stress-test Two-Bone IK retargeting and proportion-pair caching.

---

## 5. Phase 1 Tooling-First Roadmap (Pre-Game Implementation)

1. **Workspace & Schema Foundation:** Initialize Cargo workspace, `schemas/manifest.schema.json`, and `engine-bridge` (`GameBridge`, `CommandQueue`, `WorldSnapshot`, `MockBridge`).
2. **CLI Manifest Linter & Pack Validator:** Standalone CLI (`scene-lint`) checking clip hash integrity, orphaned graph nodes, SemVer pack dependencies, and Blender bone-mask/IK-pin conventions.
3. **Headless Deterministic Simulator:** `MockBridge`-backed test harness simulating multi-actor graphs, `1Hz` `actor-sim` ambient triggers/aborts, and hot-reload generation swaps in CI.
4. **Plugin SDK & Conformance Runner:** C-ABI header generation (`cbindgen`), starter templates (Rust, C++, C#, Lua), and an automated conformance test suite that third-party modders can run to verify their plugins against the SDK contract.
5. **Blender Pipeline Spec:** Formalize coordinate-space mapping (Blender Z-up right-handed → RAGE), armature bone naming, and `manifest.toml` auto-export conventions.

---

## 6. Verification Prompts for the Higher-Reasoning Model
1. Audit the `engine-bridge` `WorldSnapshot` + SPSC `CommandQueue` split for subtle frame-latency or stale-handle edge cases under `1–10` concurrent IK scenes.
2. Verify the `plugin-sdk` C-ABI memory ownership model (`sdk_free_*` + opaque handles + `mlua` sandboxing) for ABI forward-compatibility across minor framework versions.
3. Review the `ManifestSnapshot` generational swap and refcount-diffing lifecycle to guarantee zero RAGE streaming-budget leaks during live hot-reloads.
4. Design the concrete `manifest.toml` schema and `schemas/manifest.schema.json` specification before scaffolding `scene-core`.

---

## 7. Locked-In Architectural Audit Decisions & Invariants (Post-Review)

The following refinements resolve edge cases surfaced during the Lead Architect audit and supersede conflicting draft bullets above:

1. **Sync `scene-core` / Async `actor-sim` Execution Split:**
   - Run `scene-core` (1–10 active IK scenes) **synchronously on the host game's main simulation tick** for zero-frame Two-Bone IK latency.
   - Offload `1Hz` `actor-sim` world sweeps, sidecar I/O, and `notify` hot-reload parsing to background threads reading from a **triple-buffered, zero-allocation `WorldSnapshot`** (pre-allocated flat bone/actor pools cleared in-place).
2. **Dual-Channel `CommandQueue` & Generational Handles:**
   - Split commands into a **lossless `Lifecycle` channel** (streaming dict requests/releases, appearance snapshot/restore, collision/AI locks) and a **lossy `PerFrame` channel** (IK pins, pelvis offset, gaze, Euphoria stiffness; drop-oldest under backpressure).
   - Tag every entity with `EntityHandle { raw: u32, gen: u32 }` plus `TickId` so `rage-backend` safely drops commands targeting recycled RAGE handles.
3. **`asi-loader` Panic & RAGE Fiber Safety:**
   - Compile `asi-loader` with **`panic = "unwind"`** (not `panic = "abort"`) so `catch_unwind` actually traps panics at every `extern "C"` and `hudhook` boundary without killing GTA VI.
   - Enforce **strict RAGE script-fiber affinity**: all `rage-backend` native calls run exclusively on the hooked RAGE script fiber, never from `hudhook`'s DX12 render thread or `actor-sim` worker threads.
   - Include a **single-player-only anti-cheat safety gate** that refuses to hook or goes dormant if Online mode or active anti-cheat is detected.
4. **Cross-DLL Interning & Plugin ABI Safety:**
   - Replace process-local `ustr` pointers across DLLs with deterministic **xxHash3-64 `InternedId(u64)`** backed by a host-owned `lasso::ThreadedRodeo`.
   - Use two-way ABI negotiation (`plugin_query_info` + `abi_major`/`abi_minor`/`struct_size`), `#[repr(u32)]` constants, 64-bit generational opaque handles, caller-provided scratch buffers on hot paths, and a deferred command queue to prevent re-entrancy during `Handled`/`PassThrough` hook chains.
   - Harden `mlua` 5.4 sandboxing by stripping unsafe stdlib modules (`io`, `os`, `package`, `debug`, `dofile`, `loadfile`), capping pattern lengths and memory, stamping transient userdata with `tick_epoch`, and applying a per-plugin circuit breaker.
5. **Streaming Ledger & Quantized N-Actor IK Cache:**
   - Manage RAGE animation dict refcounts centrally in `AnimStreamLedger` (`manifest_refs` + `active_scene_refs`), keeping retired `ManifestSnapshot` generations in a bounded list with a max-drain grace timeout for looping scenes.
   - Quantize skeleton metrics to **5 mm buckets** (plus separate `heel_offset_mm`), key proportion-pair offsets by `(AnimHash, RoleSlotId, ActorSkeletonHash, TargetSkeletonOrAnchorHash)`, and run a deterministic 6-step IK solve with soft-stretch clamping (`0.995 * (L1 + L2)`) and bone-local pole vectors.
6. **Versioned JSON Sidecar Persistence:**
   - Store `actor-sim` NPC memory and `CustomMeter` state in **UTF-8 JSON** inside a versioned, checksummed envelope keyed per native save slot (`saves/<slot_hash>.simstate`), written atomically (`.tmp` → `sync_all` → rename + `.bak`), serializing canonical string keys instead of raw interned integers (with optional zstd compression flag for future growth).
7. **Cross-Platform Dev Ergonomics (macOS Dev / Windows Target):**
   - Gate Windows-only APIs (`hudhook`, `DllMain`, `rage-backend` hooks) behind `#[cfg(target_os = "windows")]` so `cargo test --workspace` and all Phase 1 headless tooling run natively on macOS.

## 8. Dual-Audience Debugging & Observability Toolset (Human + AI)

Built incrementally alongside Phase 1 so both modders and AI coding agents have deterministic, machine-readable diagnostics:
1. **Dual-Format CLI Diagnostics (`--format human|json`):** Every `scene-cli` subcommand emits stable error codes (e.g., `E0204`), exact file/field paths, and fix hints.
2. **Deterministic Trace Recorder & Diff (`scene-cli diff`):** Records per-tick `WorldSnapshot` hashes, `SceneCommand` streams, transitions, and `AnimStreamLedger` refcounts to `.trace.jsonl` for golden-file regression diffs.
3. **Headless IK & Skeleton Probe (`scene-cli ik-probe`):** Evaluates scenes across a height/surface matrix (5'0" vs. 6'5", slopes, vehicle hoods) reporting numeric invariants (hand-to-target error mm, knee flexion deg, pole flips) plus optional standalone HTML/SVG 2D stick-figure projections.
4. **Crash-Blame Ring Buffer & Frame Profiler (`asi-loader`):** Zero-allocation ring buffer of the last ~256 events flushed to `logs/crash-context.json` on panic/crash alongside per-plugin µs frame-time budgets.
5. **Save-State & Plugin ABI Inspector (`inspect-save`, `abi-check`):** Validates sidecar checksums/migrations and fuzz-tests compiled C/C++/C#/Lua plugins for stale handles, re-entrancy, and Lua budget enforcement.

