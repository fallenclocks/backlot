---
title: "Backlot Universal Architecture & Execution Roadmap"
description: "Master 4-layer Universal Game Bridge architecture, red-team guardrails, 18-archetype coverage, and Phase 0-4 roadmap."
---

> **Maintenance Rule (Living Document):** This file is the single architectural source of truth for **Backlot** across **RDR2 (`rdr2_testbed` / RAGE 8)** and **Grand Theft Auto VI (`rage9` / Windows `x86_64`)**. Whenever a phase milestone, crate change, or bug fix lands, check off `[ ]` -> `[x]`, update the **Baseline** below, and prune superseded notes immediately so no dead legacy documentation accumulates.

- **Checkbox Legend:** `[x]` Implemented, offline tests pass (says nothing about the running game) · `[-]` In Progress · `[ ]` Planned
- **Status Labels:** **offline-only**, **wired-but-unverified** and **live-verified** are defined once in [`ROADMAP.md` — Status Labels](/contributing/roadmap/#status-labels). Nothing in this document is labelled live-verified: the repository's only in-game record is a written note from one manual session on 2026-12-06 (see the same section). Each phase in Section 6 ends with a status table, and [`ROADMAP.md` — Known Gaps](/contributing/roadmap/#known-gaps) lists what is confirmed missing.
- **Baseline:** `v0.2.0-preview.1` + **Phases 0–3.5, Animation/Body/Tooling Phases A–F & Epic #17 (V2 Algorithms) implemented and tested offline; Epic #18 (V2.1 Universal Anatomy & Blender 1:1 WYSIWYG) In Progress** (`backlot-runtime`, `backlot-bridge`, `backlot-cast`, `backlot-vfs`, `backlot-audio`, `backlot-menu`, calibrated 62-bone `rage9_biped_v1` bijection, general 5-finger grasp synthesis, Task-Priority DLS whole-body IK + CoM balance, landmark-anchored elliptical corridors, `AnatomicalSoftTissueSolver` + 64-byte GPU `DeformFieldPod`, `WorldPerceptionSnapshot`, **C-ABI `v0.12`**, **`93` Lua `host.*` APIs**, **`27` `HookKind`s**)
- **V2 / V2.1 Subsystem Specs:**
  - [`ARCHITECTURE_V2_ALGORITHMS.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md) — Engine-agnostic V2 contracts: bijective `rig_calibration.json` retargeting, 62-bone registry, hybrid grasp synthesis, prioritized whole-body IK, landmark corridors, sub-skeleton facial synergies, and `WorldPerceptionSnapshot`.
  - [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md) — V2.1 universal custom anatomy (`custom_landmarks`, `soft_tissue_profiles`, `@role:aux.*` orifice/spreader rings), anisotropic elliptical pre-entry funnels, 64-byte elliptical `DeformFieldPod`, multi-part `contact_archetype` synthesis, XPBD chains, `source_pelvis_height_mm`, and Blender 1:1 WYSIWYG studio contracts.
  - [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/) — Zero-fork developer guide for third-party body-mod and animation framework authors.
- **License & Policy:** Clean-room, open-source (`MIT OR Apache-2.0`), **strictly single-player only** (fail-closed three-state Online & anti-cheat gate, described in [`player-guide.md`](/start/player-guide/); zero Rockstar copyrighted binaries, keys, or assets shipped).

### Active Vertical Slice Epics (Core RAGE Integration Pivot)

> **Rendering Policy Update:** Post-Present DX12 3D custom-mesh rendering (`crates/backlot-native/c_src/dx12_overlay_renderer.cpp`) is **demoted strictly to a debug/cutaway QA visualizer** (HUD, wireframe corridors, anatomy verification). Shipping character meshes, clothes, and soft-tissue deformation run natively inside RAGE's G-buffer and `fiDevice` VFS (`VS2` & `VS3`).

The tables below state each epic's goal. Its current status, with the reason, is in [`ROADMAP.md`](/contributing/roadmap/#active-vertical-slice-epics-core-rage-pivot): VS1 **wired-but-unverified** (mesh response offline-only) · VS2 **offline-only** · VS3 **offline-only** (three garment actions wired-but-unverified) · VS4 **offline-only** (wanted level wired-but-unverified) · T1A, T1B **wired-but-unverified** · T2A **offline-only** · T2B **wired-but-unverified** pose path (Euphoria, cloth, rope offline-only) · T3 composer **wired-but-unverified**, tools **offline-only**.

| Slice | GitHub Epic | Core Focus & Exit Criteria |
| :---: | :--- | :--- |
| **VS1** | [#19 — Slope- & Height-Invariant Alignment, Relative 6-DoF IK & Penetration Response](https://github.com/fallenclocks/backlot/issues/19) | Contour-line placement + shared scene contact frame + differential leg slope/stair IK + relative contact-space 6-DoF IK (zero `approach_weight == 0` dead-zone) + continuous orifice/penetration response + Dual-Quaternion Skinning (`DQS`) |
| **VS2** | [#20 — Native RAGE G-Buffer GPU Soft-Tissue Deformation](https://github.com/fallenclocks/backlot/issues/20) | Dispatch `backlot_tier2_deform.hlsl` directly inside RAGE's native skinning / G-buffer pass so vanilla and custom characters retain full scene depth, shadows, PBR skin shaders, and weather wetness |
| **VS3** | [#21 — Live `fiDevice` VFS, Clothes-Over-Body Layering & Dynamic Anatomy Grafting](https://github.com/fallenclocks/backlot/issues/21) | Live `fiDevice` asset streaming, `GarmentActionKind` wardrobe layering, dynamic `crSkeleton` + `lowr`/`uppr` NPC surface probing, skin-matched modular `.ydd` grafting, and GTA VI native zero-graft binding |
| **VS4** | [#22 — Composable RAGE World, Physics (Euphoria) & Event Primitives SDK](https://github.com/fallenclocks/backlot/issues/22) | Neutral low-level `CFragInstNM` / `CEvent` / `CWanted` / weather / interior primitives exposed via C-ABI + Lua 5.4 `host.*` so third-party developers compose custom reactions on top of Backlot without bloating the animation core |

#### Next-Gen Tiered Future Epics (Execution Order: `VS1–VS4` -> `T1A–T1B` -> `T2A–T2B` -> `T3`)

| Tier | GitHub Epic | Scope & Native-Body Compatibility |
| :---: | :--- | :--- |
| **T1A** | [#23 — Interaction-Mesh Spatial Topology Retargeting & Geometry-First Affordances](https://github.com/fallenclocks/backlot/issues/23) | ~15–30 node Laplacian Interaction Mesh + `< 0.2 ms` Havok surface primitive scan (Wall/Cylinder/Ledge/Seat/Prone/Slope/Vehicle) so 1 `.bclip` adapts to any body size, pipe/tree radius, or ledge with **100% native vanilla bodies** |
| **T1B** | [#24 — Contact-Preserving Auto-Transitions & Anti-Looping Procedural Life Engine](https://github.com/fallenclocks/backlot/issues/24) | Collision-free transition arcs keeping shared contacts anchored + breath-coupled tempo drift, weight shifts, re-grips, and exertion tremors on **100% native vanilla bodies** |
| **T2A** | [#25 — Biomechanical Tension-to-Shader Micro-Material Feedback](https://github.com/fallenclocks/backlot/issues/25) | Per-vertex strain in VS2 `backlot_tier2_deform.hlsl` driving G-buffer micro-wrinkle normals, subsurface flush/blanching, and localized moisture sheen under Rockstar lighting (**100% native & custom**) |
| **T2B** | [#26 — Live Physics-Coupled Direct Touch & Bidirectional Momentum Transfer](https://github.com/fallenclocks/backlot/issues/26) | Interactive mid-scene grabbing/pulling via DLS IK + Euphoria balance, inter-actor momentum coupling into springs/cloth/hair, and RAGE rope/XPBD tethers (**100% native**) |
| **T3** | [#27 — Zero-Friction Creator Ecosystem & Nexus/MO2 Readiness](https://github.com/fallenclocks/backlot/issues/27) | *Last phase (after core proven live):* In-game Pose/Spline Composer, contact-aware `import-motion` (BVH/FBX/SMPL), and Nexus Mods / MO2 / Vortex USVFS-clean deterministic layering |

---

## 1. North Star & Why Skyrim / Cyberpunk 2077 Scaled Past GTA V / RDR2

Skyrim Special Edition (`~145,800+` Nexus mods) and Cyberpunk 2077 (`~27,900+` mods in 5 years **without** a Creation Kit at launch) proved that even a closed proprietary engine unlocks massive community creativity once four technical walls are removed. Legacy GTA V (`ScriptHookV` / `RPH` / `SHVDN` / `OpenIV`) and RDR2 (`~6,760+` mods) stalled because of solvable engineering friction:

| Solvable Technical Wall in Legacy GTA V / RDR2 | How Backlot Eliminates It |
| :--- | :--- |
| **1. Monolithic `.rpf` & Last-File-Wins `.ymt`/`.meta` + Pool Crashes** | **Virtual Asset Mounting + Load-Time Delta Patching + Auto Pool Scaling (`backlot-vfs`, Phase 3):** Mount drop-in loose/compressed assets cleanly without touching `.rpf` or `dlclist.xml`, apply composable TOML/YAML record deltas (`catalog_sp`, `metapeds`, `handling`, `weapons`, `crimevalues`, `timecycle`) before RAGE bakes physics, and auto-scale entity/packfile/heap limits (no `gameconfig.xml` guesswork or LML ghost towns). |
| **2. Closed-Source Single-Maintainer ScriptHook Cliff & Loader Wars** | **Open-Source Self-Healing Bridge (`backlot-scan` + `backlot-native`):** `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), `dump-anchors`, `auto-sig`, and `Backlot.asi` as the single script-fiber owner end multi-week Title Update blackouts and `SHV` vs `RPH` vs `SHVDN` fiber collisions. |
| **3. Impossible 1-Click Modpacks** | **Split Storage + Conflict Linting + Signed Mod Store:** `<GAME_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`, SemVer conflict resolution, `backlot-cli install`, and VEH crash-blame attribution let players stack large modlists without XML surgery. |
| **4. Missing High-Level Creative Primitives** | **Universal Game Bridge + Animation/World Modules:** First-class 1-line custom clips (`.bclip` + Multi-Chain 6-DoF IK + `.bsdf` without `.ycd` hell), persistent `QuestGraph` & `DynamicAlias`, 24h AI Packages, shared DX12/Vulkan HUD & overlay hook, and 3D `.ogg`/`.wav` spatial audio + lip-sync. |

---

## 2. Target 4-Layer Architecture & Naming Convention

```text
+----------------------------------------------------------------------------------+
| LAYER 3 -- FIRST-PARTY FRAMEWORKS & USER MODS (all equal citizens on the Bridge) |
|   [Animation & Scenes (backlot-stage)]  [Living World & Quests (backlot-cast)]   |
|   [MCM / HUD / Prompts (backlot-menu)]  [Freecam / Chaos / Economy / NSFW / RPG] |
+----------------------------------------------------------------------------------+
| LAYER 2 -- PLUGIN SDK & HOST-MEDIATED RPC (backlot-plugin-abi + backlot-sdk)     |
|   Frozen C-ABI vtable (Rust + C/C++17) + sandboxed Lua 5.4 (`host.*`)            |
|   Hash-dispatched `export` / `call_export(plugin_hash, fn_hash, payload)` RPC    |
|   Owner-scoped RAII teardown, instruction/frame budgets, fail-closed safety      |
+----------------------------------------------------------------------------------+
| LAYER 1 -- UNIVERSAL GAME BRIDGE & RUNTIME (backlot-bridge + backlot-runtime)    |
|   Clean domain APIs: Native Invoker · Script Globals · Async Streaming · Entity  |
|   Ped · Vehicle · Weapon · Economy · Camera · Input · Events · 1-Line PlayClip   |
|   Lean 2-Rule Arbitration (surfaced `EntityLeaseRegistry` + `ForceImmediate`,    |
|   stateless per-frame reducers for native states) · Triple-Buffered Snapshots    |
+----------------------------------------------------------------------------------+
| LAYER 0 -- DISCOVERY, REFLECTION & ENGINE HOOKS (backlot-scan + backlot-native)  |
|   Single RAGE ScriptFiber · SEH (__try/__except) Native Calls & Mem Reads        |
|   Read-only `parManager` dumper · `RegisterNative` + `.ysc` crossmap analyzer    |
|   `iced-x86` detours (VTable/IAT/fiber-first) · Double-buffered `CrSkeleton`     |
|   DX12/Vulkan Present + WndProc (Phase 1) · `fiDevice`/VFS + `backlot-audio` (P3)|
+----------------------------------------------------------------------------------+
```

### Layers Are Responsibilities, Tiers Are Dependencies

The four layers above group crates by **what they are responsible for**. They are not the order in which crates depend on each other: `backlot-runtime` sits in Layer 1 yet depends on the Layer 3 crates `backlot-stage`, `backlot-cast` and `backlot-menu`, while `backlot-bridge` (Layer 1) and `backlot-menu` (Layer 3) depend on nothing in the workspace.

The real dependency order is the tier table `TIERS` in [`crates/backlot-cli/tests/workspace_layers.rs`](https://github.com/fallenclocks/backlot/blob/main/crates/backlot-cli/tests/workspace_layers.rs). That test fails if a crate depends on a crate in its own tier or a higher one (dev-dependencies included):

| Tier | Crates | May depend on |
| :---: | :--- | :--- |
| **T0** | `backlot-plugin-abi`, `backlot-menu`, `backlot-bridge`, `backlot-scan`, `backlot-loader` | no workspace crate |
| **T1** | `backlot-vfs`, `backlot-audio`, `backlot-sdk`, `backlot-menu-asi` | T0 |
| **T2** | `backlot-native`, `backlot-stage` | T0–T1 |
| **T3** | `backlot-cast` | T0–T2 |
| **T4** | `backlot-runtime` | T0–T3 |
| **T5** | `backlot-asi`, `backlot-cli` | T0–T4 |

- `backlot-native` and `backlot-stage` are siblings in T2 and must never depend on each other, in either direction. `backlot-runtime` is the lowest crate that uses both.
- Two crates also have a pinned external-dependency allowlist: `backlot-plugin-abi` may have none and `backlot-menu` may have only `serde`.
- [`crates/README.md`](https://github.com/fallenclocks/backlot/blob/main/crates/README.md) lists every crate with its role, layer and tier.

### Crate Naming Policy
- **Keep the `backlot-*` umbrella prefix** across the entire platform so modders and players see one cohesive, mutually compatible suite rather than 10 unrelated tool brands.
- **Use boring, literal subsystem names** for every newly extracted/added crate and avoid ambiguous metaphors in API docs:
  - **Original Core (`Layer 0–3`):** `backlot-loader`, `backlot-scan`, `backlot-native`, `backlot-bridge`, `backlot-plugin-abi`, `backlot-sdk`, `backlot-stage`, `backlot-cast`, `backlot-menu`, `backlot-menu-asi`, `backlot-asi`, `backlot-cli`.
  - **Extracted/Added Crates (all three now exist; the workspace has `15` crates):**
    - `backlot-runtime` *(Phase 2 — extract `RuntimeHost`, worker scheduler, IPC, and diagnostics out of the `backlot-asi` `cdylib` shell)*.
    - `backlot-vfs` *(Phase 3 — virtual `.rpf`/asset mounting, load-time `.meta`/`.ymt` delta patching, `AutoPoolAdjuster`)*.
    - `backlot-audio` *(Phase 3 — 3D spatial `.ogg`/`.wav` mixer, Virtual Radio, `FACIAL_*` viseme lip-sync)*.
  - **Planned `v0.2` Cleanup Rename:** When cutting a major SDK cleanup (`0.2.0`), align `backlot-stage` -> `backlot-anim` (animations, `.bclip`, IK, scenes) and `backlot-cast` -> `backlot-world` (NPC sim, chronicles, relationships, quests) so crate names match their modules one-for-one.

---

## 3. Adversarial Red-Team Guardrails (Non-Negotiable Engineering Rules)

Every design choice in this roadmap must obey these hard guardrails derived from red-teaming RAGE engine realities:

1. **NO Live-RAM `parManager` / `parStructure` Mutation:** Never mutate deserialized `CHandlingData`, `CBaseModelInfo`, or `parStructure` instances in RAM. Mutating live PSO structs does not recompute baked Havok `phArchetypeDamp` inverse-inertia tensors, races `CStreaming` worker threads, and corrupts `sysMemAllocator` free-lists on `atArray`/string reallocation. Use `parManager` **strictly read-only for offline/boot discovery**, and perform all record delta patching at **load/parse time via `fiDevice` (`backlot-vfs`)** before RAGE bakes physics or GPU buffers.
2. **NO Transactional World Undo Journal:** Never try to invert arbitrary past gameplay mutations (`+$5,000` cash, spawned shootout peds) via an undo log on plugin hot-reload. Use **strict owner-scoped RAII cleanup** on plugin unload/reload: despawn plugin-owned entities/blips/VFX, release active leases, decrement streaming refcounts, and clear registered hooks/UI/hotkeys.
3. **NO Hot-Path String URI Property Graph (`entity://ped/<id>/...`):** Never parse string URIs at 60–120 FPS or hide incompatible engine semantics behind one `get`/`set` interface. Expose **typed, batched POD snapshots** (`ActorSnapshot`, `VehicleSnapshot`, `CameraState`) and explicit APIs that reflect true RAGE semantics: fast cached reads, side-effectful script-fiber natives, and refcounted async streaming (`request_model(hash, on_loaded)`).
4. **NO Cached Foreign COM VTable Pointers Across Hot-Reloads:** Never hand raw DLL vtable pointers (`*const ForeignVTable`) directly from Plugin A to Plugin B where `FreeLibrary` causes `0xC0000005` UAF crashes on reload. Inter-mod APIs go through **host-mediated, hash-dispatched RPC (`export` / `call_export(plugin_hash, fn_hash, payload)`)** inside `backlot-sdk` with zero retained foreign pointers.
5. **NO Lua or Plugin Callbacks on `sysTaskManager` Worker Threads:** RAGE evaluates `crMotionTree` / `crFrame` / `fwAnimDirector` across parallel worker threads. Never invoke `mlua` or arbitrary plugin callbacks off those workers (which deadlocks, races `sysTaskManager`, or corrupts Lua VMs). All plugin code runs strictly on the **single RAGE script fiber**; pose overrides flow through a **double-buffered, lock-free `CrSkeletonWriteBatch` (`RageMat34V`)** consumed by `backlot-native`'s C++/Rust post-anim pass.
6. **NO Blanket Gameplay Tracing vs. Arxan:** Never detour thousands of RAGE functions simultaneously at runtime. Rely on offline `backlot-cli dump-anchors` / `auto-sig`, targeted single-entity `StructProbeDiff`, and selective whitelisted sniffing (`DATABINDING`, `CEvent`, opted-in native hashes).
7. **Mandatory Live-Game Safety & Binding Discipline:**
   - Wrap all live native invocations (`ScrNativeCallContext`) and raw game memory reads in **Win32 SEH (`__try/__except`)** — Rust `panic = "unwind"` cannot catch `0xC0000005`.
   - Prefer **VTable swaps, IAT hooks, script-thread hooks, and data pointers** before `.text` inline prologues where Arxan checksum guards run.
   - Fix **BattlEye / Anti-Cheat timing races** in `backlot-loader` + `backlot-asi`: defer the Online/AC check past initial proxy `DllMain` / periodically verify on-thread before enabling any hook (never only once before `BEClient_x64.dll` maps).
   - **Freeze native language targets to Rust + C/C++17 + Lua 5.4** until the live Windows RAGE runtime is proven end-to-end (stale C# bindings removed in Phase 0; reconsider C# only post-Phase 2).
8. **Lean 2-Rule Arbitration (Avoid Over-Arbitration):**
   - Coarse **`EntityLeaseRegistry`** with **surfaced conflict results** (never silent `let _ = leases.acquire(...)`) plus a **`ForceImmediate` escape hatch** for zero-lag Freecam, Photo Mode, and VR camera overrides.
   - **Stateless per-frame reducers** for shared native states (`min` time-scale, OR'd `SuppressGameControls` bitmask), reserving **keyed modifier stacks** strictly for Backlot-owned state (`custom_meters`, `status_tags`) and load-time `backlot-vfs` record patches (eliminating base-value drift against `.ysc` writers).

---

## 4. 18-Archetype Popular Mod Coverage Matrix

Backlot is explicitly engineered so builders can create **any** major single-player mod archetype cleanly on top of the Bridge without writing bespoke loaders, DirectX hooks, or competing script hooks:

| # | Mod Archetype (Skyrim / CP2077 / GTA V / RDR2 Examples) | Required Engine Primitives | Backlot Delivery Module |
| :-: | :--- | :--- | :--- |
| **1** | **Law Enforcement & Career** *(LSPDFR, ELS, RDRFR)* | `CEvent`/`CShockingEvents`, dispatch suppression, `CWanted`, sirens, cuff/surrender agency, prompts/CAD UI | Phase 1–2 Bridge + `backlot-menu` |
| **2** | **Chaos / Live Directors** *(Chaos Mod V, Crowd Control)* | Keyed `time_scale`/`gravity`/`screen_fx`, pool iterators, control invert/remap, timers, `.ogg`/`.wav` cues | Phase 2 Bridge + `backlot-audio` |
| **3** | **Trainers & World Sandboxes** *(Rampage, Menyoo, AMM)* | Fast pool enum, `spawn_*`, variation enum, gizmo `SetActorRootTransform`, dev console (`m.console`), hotkeys | Phase 1–2 Bridge + `backlot-menu` |
| **4** | **Visuals, Weather & PostFX** *(NaturalVision, Vestigia, ENB)* | Virtual `timecycle`/`visualsettings`/`weather` patching, shared DX12/Vulkan `Present` + depth hook | Phase 1 Render + `backlot-vfs` (P3) |
| **5** | **Euphoria Physics & Damage** *(PDO, WERO, PLANCK)* | `OnActorDamaged`/`OnMeleeImpact` (modify/veto), `SendEuphoriaMessage` (`CFragInstNM`), `apply_impulse`, `OnPreDeath` | Phase 2 Bridge + `backlot-vfs` (P3) |
| **6** | **Wardrobe, Weapons & Vehicles** *(WhyEm's DLC, ArchiveXL, TweakXL)* | Virtual `.ydd`/`.ytd`/`.ydr`/`.yft` mount, load-time `catalog_sp`/`metapeds`/`handling`/`weapons` deltas, auto pools | `backlot-vfs` (Phase 3) + Stage/Bridge |
| **7** | **Crime, Stealth & Law Balancing** *(Crime & Law Rebalanced)* | `on_shocking_event` (cancel/rewrite), LOS `raycast`, noise/light exposure, `PoliceBoloSnapshot`, `CWanted` tuning | `backlot-native` + Phase 2 Bridge |
| **8** | **Quests, Bounties & Heists** *(Bounty Hunting Exp., LotD)* | Persistent `QuestGraph`, `DynamicAlias` rebinding, blips/waypoints, door locks, `.ysc` script suppression, cosave | `backlot-cast` + Phase 3 Quests |
| **9** | **Economy, Banking & Businesses** *(Old American Art, Atelier)* | `get/adjust_money`, `OnTimeSkip`, shop/inventory registry, `PropertyRegistry`, teleport/fade, vehicles | Phase 2 Bridge + `backlot-cast` |
| **10** | **Survival, Needs, Camp & Medical** *(Basic Needs, Frostfall)* | Native stat/core sync, lifestyle `custom_meters`, `status_tags`, conditional `[[anim_layers]]`, decals, `ScreenFx` | `backlot-stage` + `backlot-cast` + P2 |
| **11** | **Companions, Gangs & Choreographed Scenes** *(Inigo, NFF, OStim)* | 24h AI Packages (follow/sandbox), multi-actor `.bclip` + 6-DoF IK + `[sockets]` + `.bsdf`, VIP memory, `Lease`s | **`backlot-stage` + `backlot-cast`** |
| **12** | **AI / LLM Autonomous NPCs** *(Mantella, CHIM, Sentient Streets)* | Live context stream (`localhost_ipc`), `WorldChronicle`, PCM/OGG TTS playback + `FACIAL_*` viseme lip-sync | `backlot-asi` IPC + `backlot-audio` (P3) |
| **13** | **Combat, Gunplay & Movesets** *(MCO-ADXP, OAR, TDM)* | `OnTickSim`/`OnFrame`, OAR `[[anim_layers]]`, `SuppressGameControls`, hit/parry windows, `OnWeaponFired`, hitstop | `backlot-stage` + Phase 2 Combat |
| **14** | **Interiors (MLOs), Housing & Swaps** *(CodeWalker, BOS)* | Virtual `.ymap`/`.ytyp`/`.ybn` + `.occl` carve-out, `[[world_swaps]]` (Base Object Swapper), `CDoor`/interior lights | `backlot-vfs` (Phase 3) |
| **15** | **UI, HUD & Radial Overhauls** *(SkyUI, TrueHUD, Wheeler)* | Unified `BacklotMenu` (`DATABINDING` MCM + `InputArbiter`), vanilla HUD toggles, 2D canvas & world widgets, radials | `backlot-menu` + Phase 1 Render |
| **16** | **Radio, Audio & Voice** *(RadioExt, Dynamic Audio Replacer)* | 3D spatial `.ogg`/`.wav` mixer (kills `.awc` repacking), Virtual Radio registry, `[[audio_overrides]]`, subtitles | `backlot-audio` (Phase 3) |
| **17** | **Camera, Photo Mode, FP & VR** *(Otis_Inf, SmoothCam, Luke Ross VR)* | `ForceImmediate` camera override, `camBaseCamera` matrix/FOV/near-clip, frame freeze/step, FP head hide, stereo depth | Phase 1–2 Camera/Render Bridge |
| **18** | **Co-op & Multiplayer Frameworks** *(RageCoop, Skyrim Together)* | Serializable `WorldSnapshot` + `SharedStateBags`, `EntityHandle` <-> `NetId`, deterministic clips, `OnEntityCreated` | `backlot-bridge` + Phase 2–3 |

---

## 5. Generic Extensibility for High-Detail Character, Custom Anatomy & Mature / NSFW Content

Backlot's open-source engine core stays **100% neutral** (shipping zero explicit assets or adult content) while providing **every geometric, skeletal, wardrobe, behavioral, and privacy primitive** needed so external third-party adult/NSFW packs, biomechanical character rigs, or detailed medical/wardrobe mods work seamlessly out of the box:

- **Auxiliary Bones & Non-Standard Skeletons:** Arbitrary bone naming via `resolve_bone_id`, generic `RigProfile` (`crates/backlot-stage/src/rig_profile.rs`), 256-track `.bclip` keyframes (62 canonical `rage9_biped_v1` bones + extra facial/aux translation preservation), `[custom_landmarks.<name>]`, standardized `@role:aux.*` orifice/spreader ring & chain tokens, and `BoneIdMap` (`rage8` <-> `rage9`), supporting custom bodies and appendages without touching core code.
- **Typed Anatomical Sockets, Elliptical Corridors & Soft-Tissue Deformation:** `[sockets.<name>]` (`point`, `corridor`, `chain`, `surface_patch`), anisotropic elliptical pre-entry funnels with unilateral keep-out clearance hyperplanes, `AnatomicalSoftTissueSolver` (`[soft_tissue_profiles.<name>]`) + bit-matched 64-byte GPU `DeformFieldPod` (`DEFORM_FLAG_ANISOTROPIC_ELLIPSE`), multi-part `contact_archetype` synthesis, `.bsdf` quantized 3D signed-distance grids, `[[contact_drivers]]`, and second-order `[[spring_bones]]` with XPBD chain collision projection. See [`custom-body-framework-guide.md`](/animators/custom-body-framework-guide/).
- **Non-Destructive Custom Anatomy & Dynamic Clothing States:** Semantic `[garment_states.*]` (`worn` -> `open` -> `displaced` -> `removed` with exact `drawable_id`, `texture_id`, `thickness_mm`, and `WearableFlags` exposure), socket-only `[[overrides]]` packs for body proportions, and Phase 3 `backlot-vfs` virtual `.ydd`/`.ytd` + load-time `metapeds` delta patching so custom high-detail body meshes/morphs stack cleanly without replacing base game files.
- **Authoring Ergonomics & World Coexistence:** Both **1-line `play_clip`** emotes/loops and synchronized N-actor **`SceneRunner`** (regional volume retargeting, posture BFS, `PhaseWarpProfile` cadence control, live `AlignmentNudgeStore`, `FirstPersonStabilizer`), paired with opt-in `ContentRating` (`sfw` / `mature`), `WorldChronicle` privacy/witness reaction awareness, and `GTASIM1` isolated cosaves.

---

## 6. Phased Execution Plan & Progress Tracker

### Phase 0 — Architecture Lock, Legacy Purge & Audit Bug Remediation *(offline-only: documentation, cleanup and bug fixes with offline tests)*
- [x] Author living [`docs/ARCHITECTURE.md`](/contributing/architecture/) capturing 4-layer architecture, red-team guardrails, 18-archetype matrix, NSFW extensibility primitives, and literal naming guide.
- [x] Purge dead legacy docs (`docs/internal/*`) and unverified C# stubs (`include/BacklotSdk.cs`, `templates/sample-plugin-csharp/`), plus clean dead `has_external_menu_host()` / duplicate `host_get_config_str` lock / `backlot-menu-asi` workspace dep.
- [x] Fix `MockBridge` cargo feature leak in `crates/backlot-stage/Cargo.toml` so release `Backlot.asi` excludes mock code (`audit` feature-gated).
- [x] Fix `host_get_core_meter` (read real `health_norm`, `stamina_norm`, `comfort`, `stress`, `engagement`; return `NotFound` when absent instead of hardcoded `0.85`).
- [x] Fix `AddressLib` / `NativeCrossmap` visibility during native `plugin_init()`, unmanifested native hotkey draining, Lua top-level `host.register_hotkey(...)` commit, and Lua `acquire_lease` default mask (`0b101101`).
- [x] Fix `HotReloadPacks` plugin duplication leak, `SetGarmentState` rule lookup via `GarmentRegistry::lookup_any_for_slot`, and Blender `backlot_export.py` / `create_starter_rig.py` BVH ID & socket schema (`curve_bend_deg` `[f32; 2]`, `patch_radii_m` `[f32; 3]`) bugs.

### Phase 1 — Live RDR2 Proof-of-Life ("Minimum Killer Core" on `rdr2_testbed`)
- [x] Populate initial `RDR2_TESTBED_SIGNATURE_CHAINS` symbols (`rdr2_script_fiber_tick`, `rdr2_ped_pool`, `rdr2_vehicle_pool`, `rdr2_native_registration_table`, `rdr2_data_file_mgr`, `crSkeleton::Update`, NM/cloth/UI chains; AoB patterns stay clean-room / offline-scanned via `backlot-cli scan`) and ship 64 verified RDR2 native hashes + `joaat` (`crates/backlot-native/src/rdr2_natives.rs`).
- [x] Hook an actual RAGE script fiber in `win32_entry.rs` via zero-static-link `ScriptHookRDR2.dll` PE exports (`scriptRegister`/`scriptWait`/`scriptUnregister` + `hinst_dll` pass-through) and switch to `Rage9Bridge::new_strict()` + `bind_current_thread_as_script_fiber()`.
- [x] Implement MSVC SEH (`c_src/seh_shim.c` + `try_seh` + `veh_handler` suppression cooperation), `LiveNativeHandlerTable::invoke_live_seh`, `ScrNativeCallContext::push_cstr`, and live dual-mode (`ScriptHookRdr2` / `DirectRage` / `StubFallback`) native & `WorldSnapshot` capture inside `Win32Rage9Ops`.
- [x] Fix BattlEye/Anti-Cheat startup race in `backlot-loader` & `backlot-asi` (`gate_settle_delay_ms`, 9-DLL probe + pre-`LoadLibraryW` re-check, `GameBridge::is_online_session_active()`, and continuous 30-tick / Online-native fail-closed halt in `LiveBootstrapSession`).
- [x] Wire dynamic DX12/DXGI `Present` + `ResizeBuffers` + `WndProc` detours + lock-free triple-buffered `OverlayFrameQueue` & 3D `CameraProjection` into `backlot-native` and `RuntimeHost::build_overlay_draw_list` (zero static `.lib` links).
- [x] Implement wait-free triple-buffered `CrSkeletonWriteQueue` (`RageMat34V`) pose injection in `backlot-native::cr_skeleton` & validate 3 live-ready Phase 1 PoC mods (`showcase/phase1-pocs/`):
  1. **Freecam** (`backlot.poc.freecam` + `F6` toggle + menu sliders)
  2. **1-Line Custom Emote ("Floss")** (`backlot.poc.floss` BVH-converted `.bclip` + `F7` / radial trigger)
  3. **Gameplay Sandbox** (`gameplay-sandbox` cash / weapon / vehicle / `EVENT_SHOCKING_GUNSHOT_FIRED` + `F8` toggle)

**Phase 1 status: wired-but-unverified.** Every row is a code path into the game process. One manual session on 2026-12-06 saw the safety gate confirm, the hooks arm and `live smoke` pass ([`ROADMAP.md` — Status Labels](/contributing/roadmap/#status-labels)); no evidence file is committed and no row is relabelled, so "Proof-of-Life" is still the goal, not a result.

| Row | Status | Note |
| :--- | :--- | :--- |
| Signature chains, native hashes | wired-but-unverified | In `RDR2_TESTBED_SIGNATURE_CHAINS` only the ped pool, vehicle pool and `crSkeleton` update entries carry patterns. The other `14` are names with empty pattern lists (including `rdr2_script_fiber_tick`, `rdr2_native_registration_table`, `rdr2_data_file_mgr`, `rdr2_fi_device_mount` and `rdr2_streaming_mgr`), as are all `19` `rage_*` entries for GTA VI. Signatures are derived offline with `backlot-cli auto-sig` and `dump-anchors`; there is no `backlot-cli scan` subcommand. The native hashes were checked against the ScriptHookRDR2 SDK `natives.h` (per `rdr2_natives.rs`), not in a recorded game run. |
| ScriptHookRDR2 script fiber | wired-but-unverified | |
| SEH shim, dual-mode native and snapshot capture | wired-but-unverified | Many `Win32Rage9Ops` methods forward to the recording stub, and the live snapshot leaves several fields unfilled (see Known Gaps). |
| Anti-cheat / Online gate | wired-but-unverified | The row above describes the first version. It was replaced by the three-state gate (`Unknown` → `Confirmed` after `30` consecutive clean probes → latched `Tripped`) with staged arming: only the script-fiber foothold exists until `Confirmed`. The loader's own check is a module and launch-flag blocklist and cannot prove single-player. |
| DX12 `Present` / `WndProc` hooks, overlay queue | wired-but-unverified | In ScriptHookRDR2 mode the hooks are installed and removed on different threads without a shared lock (see Known Gaps). |
| `CrSkeletonWriteQueue`, three PoC mods | wired-but-unverified | The PoCs are validated by an offline test (`phase1_pocs_load_together_hot_reload_render_overlay_and_enforce_online_gate`). In the sandbox PoC, `host.inject_game_event` ends in the recording stub on the live backend. |

### Phase 2 — Universal Game Bridge Refactor & SDK Unification
- [x] Extract `crates/backlot-runtime` out of `backlot-asi` so `Backlot.asi` is a thin Win32 DLL shell sharing `RuntimeHost`, IPC, and diagnostics cleanly with `backlot-cli`.
- [x] Break `SceneCommand` into clean domain command streams (Native/Globals, Entity/Spawn, Ped/Weapon, Vehicle/Handling, Economy/Stats, Camera/Input, World/FX, Events, Anim/Clip, Menu/UI) with refcounted async streaming (`request_model`/`anim_dict`/`ptfx` auto-released on unload).
- [x] Unify `BacklotMenu` (`BacklotMenu.asi` <-> `RuntimeHost::menu_host`), remove `UiRegistry` radial/HUD drift, and wire `NativeDatabindingMenuBackend` + `InputArbiter` into `RuntimeHost`.
- [x] Wire `EventInterceptionPipeline::evaluate()` directly into `RuntimeHost` & expose typed mutable hook verdicts (`Allow`, `Rewrite`, `Drop`) + `OnActorDamaged`, `OnMeleeImpact`, `OnWeaponFired`, `OnEntityCreated`/`Removed`, `OnShockingEvent`.
- [x] Add **1-line `play_clip(actor, clip, opts)`** (masking, blend-in/out, loop, zero scene-manifest boilerplate) alongside `SceneRunner`.
- [x] Add **host-mediated sync inter-mod RPC** (`export` / `call_export(plugin_hash, fn_hash, payload)`), unify C-ABI `v0.9` + Lua 5.4 parity (`67` APIs incl. `host.log` + traceback diagnostics, `25` hooks), replace blocking `sync_channel` cast round-trips with CoW async batching, and fix `OnCustomEvent` payload forwarding + `register_hotkey` dispatch. *(The `v0.9` / `67` / `25` figures are the counts when this row landed; current counts are in the Baseline.)*

| Row | Status | Note |
| :--- | :--- | :--- |
| `backlot-runtime` extraction | offline-only | Crate structure; it is the crate the live session runs. |
| Domain command streams | wired-but-unverified | Commands with a live native are executed; a long list still ends in the recording stub or a no-op (see Known Gaps). |
| Menu unification, `NativeDatabindingMenuBackend`, `InputArbiter` | wired-but-unverified | Both are used by the live runtime; menu state is sent to the game as `DATABINDING` natives. The standalone `BacklotMenu.asi` is offline-only: it installs no render or input hook. |
| `EventInterceptionPipeline`, mutable event hooks | offline-only for game events | Nothing reads events out of the game. `OnEntityCreated` / `OnEntityRemoved` come from snapshot diffing (wired-but-unverified); `OnShockingEvent` fires only for plugin-injected events; `OnActorDamaged`, `OnMeleeImpact` and `OnWeaponFired` have no live source. |
| 1-line `play_clip` | wired-but-unverified | Pose path through the `crSkeleton` hook. |
| Sync inter-mod RPC, C-ABI/Lua parity | wired-but-unverified | Runs inside the live session; makes no game call. |

### Phase 3 — Skyrim-Scale Multipliers (`backlot-vfs`, `Quests`, `backlot-audio`)
- [x] Build **`backlot-vfs`**: `crates/backlot-vfs` virtual path mounting (`[[vfs_mounts]]`), load-time clean-room JSON/TOML/RAGE XML `.meta`/`.ymt` delta patching (`[[meta_patches]]`), MLO `.occl` carve-outs + position-seeded `[[world_swaps]]`, boot-time `AutoPoolAdjuster` (`gameconfig.xml` patches from `[[pool_hints]]`), and `VfsDeviceInterceptor` wired into `backlot-stage`, `backlot-scan`, `backlot-native`, and `RuntimeHost`.
- [x] Generalize `SceneRunner` + `ActorTier::Vip` into persistent **`QuestGraph` + `DynamicAlias`** state machines and **24h AI Packages** (`follow`, `guard`, `sandbox`, `ride-along`): implemented `QuestGraphRuntime`, `ScheduleEvaluator`, `LeaseScope::AiPackage` preemption, `GTASIM1` v1-compatible cosave fields, spatial zone volumes (`Sphere`/`Box`), and edge-triggered player/zone `OnCustomEvent` diffing in `backlot-cast` & `backlot-runtime`.
- [x] Build **`backlot-audio`**: `crates/backlot-audio` off-thread 3D equal-power stereo mixer (entity/bone attached, cross-interior LPF occlusion, streaming TTS PCM), clock-synced `VirtualRadioRegistry` (`[[radio_stations]]`), seeded `AudioOverrideRegistry` (`[[audio_overrides]]`), and real-time procedural `FACIAL_*` viseme lip-sync wired to `SceneCommand::ApplyBonePoseOverrides`.
- [x] Ship Stage 10C remaining DX items: in-game dev console (`m.console` / `m.command` + tab completion & 12 built-ins), `ask_text` modals (`TextPromptQueue`), runtime-writable per-mod `settings.toml` + sandboxed file storage (`ModSettingsStore`), and signed HMAC-SHA256 `store/mods.toml` + `backlot-cli install <id>` (`79` Lua `host.*` APIs verified in `docs_parity` when this row landed; `93` today).

| Row | Status | Note |
| :--- | :--- | :--- |
| `backlot-vfs` | offline-only | Mount tables, delta patching and pool plans are computed and tested offline. No `fiDevice` or streaming hook is installed, `Rage9Bridge::set_vfs_snapshot` has no caller, and `VfsDeviceInterceptor` is consulted by no game-side hook, so nothing reaches the game. |
| `QuestGraph`, `DynamicAlias`, schedules | wired-but-unverified for evaluation; offline-only for persistence and AI packages | The evaluators tick in the live runtime. Quest state is never written to disk by the live session, and `follow_entity`, `guard_position` and `sandbox_scenario` are no-ops on the live backend. |
| Zone and player event diffing | wired-but-unverified | Diffed from fields the live capture fills. |
| `backlot-audio` mixer, radio, overrides | wired-but-unverified | The live host builds the engine with a WASAPI (or null) output sink. `trigger_audio_cue` (game audio) ends in the recording stub. |
| Viseme lip-sync | wired-but-unverified | Emitted as bone pose overrides. |
| Dev console, `ask_text`, settings and storage | wired-but-unverified | Runs in the live session. |
| Mod store, `backlot-cli install` | offline-only | Offline tool. |

### Phase 3.5 — First-Class DX, Observability & Player QoL Polish *(Pre-GTA VI Bring-Up)*
- [x] **Zero-Blindness Logging, Errors & Crash Triage:** Added lock-free active-plugin VEH scopes (`veh_context.rs`), multi-gen rotating logs (`BacklotLoader.log*` + `StructuredFileLogger`), `BacklotTracingSubscriber` bridge, human-readable `crash_summary.txt` with OS-frame-skipping blame & remediation hints, automatic 3-strike Safe Mode + O(log N) `ModBisectSession`, and 10-check `boot_selftest` (`bridge_tier`, `addresslib_pe_match`, Lua sandbox, saves/logs writability).
- [x] **Live In-Game Perf Overlay, Dev Console & Studio Telemetry:** Replaced no-op DX12 consumer with indexed NDC 2D/text tessellator (`overlay_tessellator.rs`) + dynamic zero-static-link C++ D3D12 overlay renderer (`dx12_overlay_renderer.cpp`) + live swap-chain `Viewport`/`ExecuteCommandLists`/`Present`, added `[F10]` / `perf` / `resmon` Perf HUD (`PerfHudTracker`), wired `[F9]` Creator Overlay (`CREATOR_OVERLAY_ROW_COUNT = 13` actions & sliders), added **Profiler**, **Logs**, and **Streaming** tabs in offline Live Studio, and enabled auto hot-reload (`PackDirWatcher` + `PluginDirWatcher`).
- [x] **2-Minute Modder Onboarding & CLI Ergonomics:** Upgraded `backlot-cli` to `clap` 4.6 with ANSI + source-span diagnostics, `lint --fix` autofixes, `new <lua-plugin|cpp-plugin|rust-plugin|anim-pack|override-pack>`, `watch`, `logs`, `sim-plugin` mock harness, `safe-mode`, `uninstall`, and redacted `doctor --bundle <zip>` with proper non-zero exit codes, plus root `.luarc.json`, `.vscode/{settings,extensions}.json`, and [`docs/quickstart-first-mod.md`](/start/quickstart-first-mod/).
- [x] **Player-Facing QoL & Self-Healing UX:** Added built-in `[F4]` Pause Menu system tabs (**Mods & Packs**, **Keybinds & Conflicts**, **Health & Diagnostics**), bounded `ToastQueue` self-healing alerts (quarantine, circuit breaker, `.simstate.bak*` recovery, hotkey conflicts, AddressLib mismatch, Safe Mode), interactive **Welcome Guide**, scrollable/searchable/mouse+gamepad `[F4]` drawer, and 5-generation rolling `.simstate.bak*` cosave backups.

| Row | Status | Note |
| :--- | :--- | :--- |
| Logging, crash triage, Safe Mode, `boot_selftest` | wired-but-unverified | Runs in the live session; the VEH handler is installed after the safety gate confirms. It allocates and has no panic guard (see Known Gaps). No crash summary or self-test file from a game run is committed. |
| Perf overlay, Creator Overlay, auto hot-reload | wired-but-unverified | Drawn through the `Present` hook. Studio tabs are an offline tool. |
| CLI onboarding (`new`, `watch`, `logs`, `sim-plugin`, `doctor`) | offline-only | Offline tools. |
| `[F4]` system tabs, toasts, Welcome Guide | wired-but-unverified | Drawn by the overlay in the injected runtime. |
| Rolling `.simstate.bak*` cosave backups | offline-only | The live session never saves the sidecar, so no backup is ever rotated in the game. |

### Phases A–F — Live RAGE 8/9 Pose Pipeline, Grounding, Body/Wardrobe, Biomechanics & Creator Tooling *(Implemented offline; wired-but-unverified)*
- [x] **Phase A (Verified RAGE 8/9 Pose Pipeline & Bounds):** Verified 48-byte `RageTransformV` SQT local skeleton layout (`crBoneData::m_Name` `+0x30`), `CrFrameLayoutSpec` Stage-1 DOF hooks (`crmtNodeExpressions::Task` / `crmtNodeExpression::Task` / `crmtMotionTree::PoseTask`), `RagdollBoundsLayoutSpec` (`phBoundComposite`/`phBoundCapsule`), and `backlot-cli disasm-pe --verify-cr-skeleton --verify-cr-frame`.
- [x] **Phase B (Level-0 Grounding, Auto `foot_lock` & World Affordances):** Posture-gated `.bclip` `extract_foot_lock_curve` + live `LiveFootChannel`, dual heel+ball stair probing, critically-damped pelvis drop spring, contour-aligned paired slope placement, and `AnchorModelCatalog` (`[[anchor_models]]`) + 4-ray wall/tree cross-probes.
- [x] **Phase C (C1 Soft-Stretch IK, Asymmetric Body Profiles & Wardrobe Actions):** C1 `tanh` soft-stretch Two-Bone IK, 4-tier `BodyProfileRegistry` (`body_profile.toml` + `schemas/body_profile.schema.json`), directional anterior/posterior torso ellipsoids, `@role:aux.*` auto-classification, `GarmentActionKind` (`wearable_state`, `expression_squash`, `sub_mesh_mask`, `component_swap`, `remove_category`), and `GarmentRefitMode` (`natural`, `compressed`, `squished`, `rigid_armor`).
- [x] **Phase D (Corridor Hermite Waypoints, 3-Knob Biomechanics & Contact Drivers):** Bone-anchored `[[depth_waypoints]]` Cubic Hermite splines, angular cone hysteresis (`hold_aim_angle_deg`), 3-knob `CorridorBiomechanics` (`firmness`, `friction`, `responsiveness`), `stroke_drag`/`stroke_follow_through`, role-scoped `ContactDriverSpec.target_role`, and `scale_x`/`scale_y`/`scale_z`/`scale_uniform` channels.
- [x] **Phase E (Live Runtime Integration & `[F9]` Body Calibrator):** 27-row `[F9]` Creator Overlay & Live Body Calibrator (5 mm region sliders, body-proxy/corridor wireframes, user override save, author `body_profile.toml` export) wired cleanly through `backlot-menu` and `backlot-runtime`.
- [x] **Phase F (Creator & Developer Tooling Excellence):** Offline `backlot-cli calibrate-mesh` (pure-Rust `.obj`/JSON auto-calibrator) & standalone `body_profile.toml` linting, upgraded offline 3D Live Studio (directional refit preview, auto `foot_lock` timeline track, corridor spline/waypoint 3D overlay, 1-click `Export body_profile.toml`), Blender 1-click Quick-Pack FBX/BVH + `Export body_profile.toml` + Preflight Check + single-pass frame evaluation, zero-drift schemas, and updated docs.

| Row | Status | Note |
| :--- | :--- | :--- |
| Phase A pose pipeline and layouts | wired-but-unverified | The check the repository provides for these layouts is static: `backlot-cli disasm-pe --verify-cr-skeleton --verify-cr-frame` against a PE image. "Verified" in the row does not mean an in-game run; the only in-game record of the pose path is the 2026-12-06 session note. |
| Phase B grounding, `foot_lock`, affordance probes | wired-but-unverified | Probes use live shape-test natives; results feed the pose path. |
| Phase C soft-stretch IK, body profiles | wired-but-unverified | Pose path. |
| Phase C garment actions | wired-but-unverified for `wearable_state`, `component_swap`, `remove_category`; offline-only for `expression_squash`, `sub_mesh_mask` | The last two are stored and answered `Unsupported`. |
| Phase D corridors, biomechanics, contact drivers | wired-but-unverified | Pose path. |
| Phase E `[F9]` overlay and body calibrator | wired-but-unverified | Drawn by the overlay in the injected runtime. |
| Phase F creator tooling | offline-only | Offline tools. |

### Phase 4 — GTA VI PC Day-1 Bring-Up (`rage9` -> `1.0.0`)
- [ ] Run Tier-0 Safe Discovery Mode against retail `GTA6.exe` (read-only `anchors`, read-only `parManager` schema dump, early `RegisterNative` + `.ysc` arity/crossmap generation, `crSkeletonData`, `DATABINDING`) to emit candidate `BLAL` / `BLCM` / `BoneIdMap`.
- [ ] Pass automated in-game `boot_selftest.json` across `Win32Rage9Ops`, `crSkeleton::Update`, `backlot-vfs`, and `BacklotMenu`.
- [ ] Map official Leonida district hashes, audio cues, prop hashes, and tune `WorldChronicle` + `backlot-vfs` against GTA VI ambient systems.
- [ ] Cut `v1.0.0` (open public release, Nexus Mods modular archives + FOMOD, signed Windows installers, optional `backlot-plugin-abi` `crates.io` publish).