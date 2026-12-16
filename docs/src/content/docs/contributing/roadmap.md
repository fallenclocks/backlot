---
title: "Backlot Roadmap & Stage Tracker"
description: "Status label definitions, Vertical Slice epics (VS1-VS4), Next-Gen Tiers (T1A-T3), stage history, and confirmed gaps."
---

> **Implementation order** · Follow the [animation roadmap](https://github.com/fallenclocks/backlot/blob/main/ANIMATION_ROADMAP.md) and [first in-game milestone](https://github.com/fallenclocks/backlot/issues/38). RDR2 playback comes first. Vanilla fidelity varies by demonstrated capability. This page records the existing workspace and earlier epics.

Playback admission · **wired-but-unverified**. The stricter pack or scene rating applies. Mature playback requires explicit opt-in and current adult human evidence for every participant. Creatures are SFW-only. Recheck queued and running playback, reject ambiguous restricted clips and block starts during unresolved restoration. Use BACKLOT_ADMISSION_MODE=strict for public builds. Offline QA uses synthetic participants.

Paired animation · **offline-only** tools generate and edit motion with `new pair` and `key-clip`, then check poses, drift and contact gaps with `audit --expect --review`. Runtime `paired_hands` correction is **wired-but-unverified**.

[Skyrim preview in Story Mode](/start/skyrim-preview/) covers **offline-only** body and motion conversion and **wired-but-unverified** F4 proportion fitting and paired playback. Imported geometry stays offline.

> **Master Spec:** See [Universal Architecture](/contributing/architecture/) for the current 4-layer Universal Game Bridge architecture, adversarial guardrails, 18-archetype mod coverage, and Phase 0–4 execution checklist.

**Baseline Commit:** `37b17e1` + **Epic `#34` Phases 0–4 (Native Scene Authority, Pre-Expression Island IK, `schema_version = 2` Body Contract + `.bsdf` Corridors & Cleanup) implemented (`#34` Phases 0–3 `live-verified` `2026-12-08` in retail `RDR2.exe` Story Mode at `10/10` strict Epic `#17` QA gates); Phase 3.5, Phases A–F & Epic `#17` implemented and tested offline; Epic `#18` (V2.1 Universal Anatomy & Blender 1:1 WYSIWYG) In Progress**. See [Status Labels](#status-labels). (Specs: [`ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ADR_EPIC34_GATE0_NATIVE_SCENE_AUTHORITY.md), [`ARCHITECTURE_V2_ALGORITHMS.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md), [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md), [Universal Architecture](/contributing/architecture/), and [`showcase/phase1-pocs/`](https://github.com/fallenclocks/backlot/blob/main/showcase/phase1-pocs/README.md))
**Checkbox Legend:** `[x]` Implemented, offline tests pass (says nothing about the running game) · `[-]` In Progress · `[ ]` Planned  

> **Maintenance Rule:** Update the checkboxes, the status tables and the baseline commit above as each stage or sprint lands so any new session can resume immediately with full context. A checkbox records that code exists; only the status label says how far it reaches into the game.

---

## Status Labels

This is the single definition. `ARCHITECTURE.md`, `README.md`, `AGENTS.md`, `CLAUDE.md` and `crates/README.md` link here.

| Label | Meaning |
| :--- | :--- |
| **offline-only** | Implemented and tested against mocks/fakes. No code path reaches the live game, or the live backend forwards the call to a recording stub. Offline tools (CLI, Blender, linters, docs) also carry this label: they make no in-game claim. |
| **wired-but-unverified** | A code path to the live game exists (a native call, a hook, or code that runs inside the injected process), but the repository holds no recorded in-game verification. |
| **live-verified** | An in-game verification is recorded in the repository: a dated log, screenshot or QA note that can be cited. |
| **planned** | Blocked on an unstarted phase or external target release (such as GTA VI PC launch). |

- **Live-verified today (`#12`, `2026-12-07`; `#34` Phases 0–3, `2026-12-08`):**
  - The `#12` zero-restart `Backlot.asi` permanent shim + hot-reloadable `BacklotCore.dll` (`backlot-cli live reload-core`) pipeline is **`live-verified`** in retail Steam `RDR2.exe` Story Mode (`Gen 1 -> Gen 2 -> Gen 3` on same PID `23028`, `5/5` `live smoke` across all 3 generations, `dx12_readback` showing the `Core Reloaded (Gen 2)` toast, `20ms` 13-slot trampoline drain, clean unmap, `0` crashes).
  - **Epic `#34` Phases 0–3** (Candidate B1 native kinematic shell, Stage-1 1,280-bone `PRE_EXPR_IK` with neutral `PH_L/R_Hand` sockets, post-stop `AI_RELEASE` resumption, and `schema_version = 2` `backlot.poc.tonic-care:tonic_care_feed` passing **`10/10` Epic `#17` strict live QA gates** on `Gen 21` at `9.71 mm` mean / `19.51 mm` p95 & max tip-to-mouth error, `0.0°` `PH_R_Hand`, `0.00°` elbow twist, `0` SEH faults) are **`live-verified`** in retail Steam `RDR2.exe` Story Mode, archived under [`docs-internal/evidence/2026-12-08-epic34-phase3-phase4/`](https://github.com/fallenclocks/backlot/tree/main/docs-internal/evidence/2026-12-08-epic34-phase3-phase4) (alongside Phase 0–2 captures in `2026-12-08-epic34-phase{0,1,2}/`). Multi-scenario (3-actor, seated asymmetric, non-oral `.bsdf`) paths remain `wired-but-unverified` / offline-tested.
  - All other per-feature rows remain `wired-but-unverified` or `offline-only` alongside the `2026-12-06` manual RDR2 Story Mode audit note ([`2026-12-06-animation-and-contact-audit.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/audits/2026-12-06-animation-and-contact-audit.md#seen-in-the-game-on-2026-12-06)) and unattended `10/10` `live cycle` boot-smoke-screenshot-quit pass archived under [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](https://github.com/fallenclocks/backlot/tree/main/docs-internal/evidence/2026-12-06-rdr2-live-cycle). A commit subject that mentions a live run (`ced86cb`, "8/8 live QA") left no record, so it does not count.
- **Labels come from the code, not from this prose.** A row was labelled by reading the live backend (`Win32Rage9Ops` in `crates/backlot-native/src/lib.rs`), the entrypoint (`crates/backlot-asi/src/win32_entry.rs`) and the callers of each function. Where a row mixes parts, each part gets its own label. Where the evidence was unclear the weaker label was chosen.
- **Most of the December 2026 hardening work has not run per-feature in the game.** Seen in the `2026-12-06` `live cycle` and manual DirectRage DX12 runs: the safety gate going `Unknown` -> `Confirmed` with staged arming, the graphics and skeleton hooks installing after it, and `live smoke` and `live screenshot` passing. Not yet run per-feature: a gate trip, the skeleton hook in ScriptHookRDR2 mode, hook uninstall, the canonical garment slot table, `hide_vanilla` tracking, and the C-ABI v0.11+ capability table. The guarded hook entries, thread-suspended patching and the per-actor ground-normal probe have no in-game observation of their own (see [`CHANGELOG.md`](https://github.com/fallenclocks/backlot/blob/main/CHANGELOG.md), Unreleased).
- **To promote a row to live-verified:** run it in RDR2 Story Mode, commit the dated evidence (for example a `live cycle` JSON report plus screenshot under `docs-internal/evidence/`), cite it in the row, and only then change the label. GitHub issues that need live verification stay open until that happens.

---

## Active Vertical Slice Epics (Core RAGE Pivot)

> Post-Present DX12 custom-mesh rendering is demoted strictly to debug/cutaway QA visualization; shipping characters, wardrobe layering, and soft-tissue deformation move natively into RAGE's G-buffer and `fiDevice` VFS (`VS2`–`VS3`), while world/law/physics behaviors stay cleanly decoupled as composable developer primitives (`VS4`). See [Universal Architecture](/contributing/architecture/).

Each epic below ends with its status. All nine issues stay open.

- [-] **VS1 ([#19](https://github.com/fallenclocks/backlot/issues/19)) — Slope- & Height-Invariant World Alignment, Relative Contact-Space 6-DoF IK & Orifice Penetration Response *(wired-but-unverified; mesh response offline-only)*:** Contour-line stage placement, shared scene contact frame + differential leg IK, goal-driven relative contact-space 6-DoF IK (removing `approach_weight == 0` dead-zones), continuous orifice/penetration mesh response, Dual-Quaternion Skinning (`DQS`), direct IPC scene controls, and `±25 cm` slope / `0.85x–1.15x` height QA gates. **Status:** placement, IK pins and 6-DoF effectors are solved in `backlot-stage` and reach the game as bone writes through the `crSkeleton` hook, with ground heights from live shape-test natives, so the path is **wired-but-unverified**. The slope/height gates are offline tests. Dual-quaternion skinning exists only in the CPU `.bmesh` skinning used by the DX12 cutaway draw. Mesh response on a vanilla ped depends on VS2 and is **offline-only**.
- [-] **VS2 ([#20](https://github.com/fallenclocks/backlot/issues/20)) — Native RAGE G-Buffer GPU Soft-Tissue Deformation *(offline-only)*:** Intercept RAGE's DX12 ped skinning / G-buffer submission to run `backlot_tier2_deform.hlsl` directly on native character meshes with full game depth occlusion, shadows, and PBR lighting ([Native Deformation & Rendering](/contributing/native-deformation-and-rendering/)). **Status: offline-only.** The runtime publishes deform snapshots to `global_deform_queue()` each tick, but the only readers are tests. No hook on RAGE's skinning or G-buffer draw exists, `NativeGBufferDeformCache::evaluate_draw` is called only from tests, and the velocity shader blob is never bound to a pipeline. The deform compute shader is dispatched in one place only: the post-Present DX12 cutaway draw of a custom `.bmesh` body (**wired-but-unverified**, DX12 only, own depth buffer, `DebugCutawayOnly`). That draw is not the game's G-buffer and never touches a native ped mesh.
- [-] **VS3 ([#21](https://github.com/fallenclocks/backlot/issues/21)) — Live `fiDevice` VFS, Native Clothes-Over-Body Layering & Dynamic NPC Modular Anatomy Grafting *(offline-only; three garment actions wired-but-unverified)*:** Live `fiDevice` `.ydd`/`.yft`/`.ytd` streaming, `GarmentActionKind` wardrobe layering, dynamic `lowr`/`uppr` NPC surface probing, skin-matched modular grafts, and GTA VI native zero-graft binding. **Status: offline-only** for the VFS, grafting and body swap. No `fiDevice` or streaming hook is installed (`rdr2_fi_device_mount` and `rdr2_streaming_mgr` have empty signature lists), `Rage9Bridge::set_vfs_snapshot` has no caller, `BacklotFiDevice` open/read is exercised only by tests, and the graft and body-swap planners are called only from tests and `backlot-cli physics-test`. The repository has no `.ydd`/`.yft`/`.ytd` writer. The `expression_squash` and `sub_mesh_mask` garment actions are stored and answered `Unsupported`. **Wired-but-unverified:** `remove_category`, `wearable_state` and `component_swap` (with a non-zero item hash) call RDR2 shop-item natives through the canonical slot table; `under_top`, `under_bottom` and `accessory` map to no RDR2 category.
- [-] **VS4 ([#22](https://github.com/fallenclocks/backlot/issues/22)) — Composable RAGE World, Physics (Euphoria) & Event Primitives SDK *(offline-only; wanted level wired-but-unverified)*:** Platform primitives (`CFragInstNM`, `CEvent`/`CShockingEvents`, `CWanted`, weather/lighting/interior queries, and scene handoff hooks) exposed via C-ABI + Lua 5.4 `host.*` so modders compose custom reactions cleanly ([RAGE World Primitives SDK](/plugins/rage-world-primitives-sdk/)). **Status: offline-only** for most of the surface. On the live backend `host.trigger_euphoria`, `host.apply_actor_impulse`, `host.emit_shocking_event`, `host.inject_game_event`, `host.set_lethal_interception` and `host.set_pacified` end in the recording stub; `host.instruct_ped_reaction` and `host.adjust_world_reputation` do nothing; `host.get_environment` and `host.get_world_reputation` read snapshot fields the live capture never fills. `on_physical_impact` and `on_world_event` can be registered but are never dispatched. The functions are Lua-only: the C-ABI vtable carries only the hook ids. **Wired-but-unverified:** `host.set_wanted_level` (`SET_PLAYER_WANTED_LEVEL`).

### Next-Gen Tiered Future Epics (Execution Order: `VS1–VS4` -> `T1A–T1B` -> `T2A–T2B` -> `T3`)

- [-] **T1A ([#23](https://github.com/fallenclocks/backlot/issues/23)) — Interaction-Mesh Retargeting & Geometry-First Environmental Affordances *(wired-but-unverified)*:** ~15–30 node Laplacian spatial topology graph + `< 0.2 ms` Havok raycast primitive scanner (`Wall`, `Cylinder`, `Ledge`, `Seat`, `Prone`, `Slope`, `Vehicle`) so one `.bclip` fits any body build and any prop/tree/pipe radius on **100% native vanilla bodies**. **Status: wired-but-unverified.** `SceneRunner` refines limb pins with the interaction mesh and the result reaches the game as bone writes through the `crSkeleton` hook; the affordance scanner runs on live shape-test natives inside snapshot capture. The `< 0.2 ms` figure and the fit across body builds are offline measurements.
- [-] **T1B ([#24](https://github.com/fallenclocks/backlot/issues/24)) — Contact-Preserving Auto-Transitions & Anti-Looping Procedural Life Engine *(wired-but-unverified)*:** Collision-free limb relocation arcs keeping shared contacts anchored + non-periodic breathing tempo drift, weight shifts, re-grips, and exertion tremors on **100% native vanilla bodies**. **Status: wired-but-unverified.** Auto-transitions and micro-life are evaluated inside `SceneRunner` and leave as bone writes through the `crSkeleton` hook. No in-game run is recorded.
- [-] **T2A ([#25](https://github.com/fallenclocks/backlot/issues/25)) — Biomechanical Tension-to-Shader Micro-Material Feedback *(offline-only)*:** Strain-driven G-buffer micro-wrinkle normals, subsurface flush/blanching, and localized moisture roughness inside VS2's native GPU deformer (**100% native & custom**). **Status: offline-only.** `SceneRunner` computes the strain samples and the `CSMainMaterialFeedback` shader is compiled into the binary, but the shader is never bound to a pipeline and the samples have no consumer in the game's renderer. This epic cannot become live before VS2 does.
- [-] **T2B ([#26](https://github.com/fallenclocks/backlot/issues/26)) — Live Physics-Coupled Direct Touch & Bidirectional Momentum Transfer *(wired-but-unverified pose path; Euphoria, cloth and rope offline-only)*:** Interactive mid-scene grabbing/pulling + inter-actor spring/cloth/hair/Euphoria momentum transfer + RAGE rope/XPBD tethers (**100% native**). **Status:** Direct Touch grabs/impulses and XPBD tethers (C-ABI since v0.10, Lua, IPC, `backlot-cli live direct-touch` / `live tether`) change the solved pose inside `SceneRunner` and reach the game as bone writes: **wired-but-unverified**. **Offline-only:** the Euphoria velocity handoff and cloth collider injection end in the recording stub on the live backend, and no RAGE rope native is called anywhere, so a tether is a pose constraint, not a visible rope. The seven direct-touch/tether/spring/phase-warp plugin calls return `Ok` without a capability check (see [Known Gaps](#known-gaps)).
- [-] **T3 ([#27](https://github.com/fallenclocks/backlot/issues/27)) — Zero-Friction Creator Ecosystem & Nexus/MO2 Readiness *(composer wired-but-unverified; tools offline-only)*:** *(After VS1–VS4 & Tier 1/2 core proven live)* In-game Live Pose/Spline Composer, `import-motion` contact-aware retargeter, and USVFS/Nexus/MO2/Vortex load-order hardening. **Status:** the Pose Composer session runs in the injected runtime, driven over IPC (`backlot-cli live compose`), and records keyframes from the live snapshot: **wired-but-unverified**. `import-motion` and the packaging/load-order checks are offline tools with offline tests (**offline-only**); no install through MO2, Vortex or USVFS is recorded.

---

## Known Gaps

Each entry was confirmed in the code at commit `ad9c3a1`. None is tracked as a separate checkbox below.

**Safety and teardown**

- **A gate trip does not undo anything.** When the safety gate trips, `RuntimeHost::halt_without_native_output` aborts scenes in memory, discards queued commands and clears `active_custom_bodies`. It issues no native call, by design: once Online or anti-cheat has been seen, a restore would itself be a write into a protected session. The cost is that a hidden vanilla ped stays hidden and nothing else Backlot changed in the game is reverted.
- **The VEH crash handler allocates during a fatal crash.** `veh_handler` (`crates/backlot-runtime/src/diagnostics.rs`) is now wrapped in `std::panic::catch_unwind`, passes `hook_entry_guard_lint` without an allowlist entry, and cleans up its owned `dbghelp.dll` handle on uninstall, though it still builds `String`/`Vec`/`PathBuf` inside the exception handler during a crash. Fixed: [#12](https://github.com/fallenclocks/backlot/issues/12) (`Backlot.asi` permanent shim + hot-reloadable `BacklotCore.dll`, **`live-verified` `2026-12-07`** in retail `RDR2.exe` Story Mode), plus (`wired-but-unverified` offline fixes) `ProcessHooksGate` serializing `ScriptHookRDR2` graphics hook arm/uninstall and `Win32Rage9Ops::stub_fallback()` preventing late mode-switching.
- **The session cannot be asked to quit.** The IPC protocol has no quit or shutdown request; `backlot-cli live cycle` ends the game with `taskkill /T /F`.

**Calls that report more than they do**

- **Plugin `set_garment_state` changes nothing in the game.** The live backend records the value and returns `Unsupported`; clothing changes only happen through scene garment actions.
- **Seven plugin calls return `Ok` without a capability check:** `direct_touch_grab`, `direct_touch_release`, `direct_touch_impulse`, `upsert_xpbd_tether`, `remove_xpbd_tether`, `set_spring_bone_scale` and `set_scene_phase_warp`.
- **These live-backend operations end in the recording stub:** `set_euphoria_stiffness`, `set_euphoria_velocity_handoff`, `set_facial_expression`, `set_playback_rate`, `trigger_witness_alert`, `trigger_audio_cue`, `swap_variation`, `inject_cloth_colliders`, `set_wearable_prop`, `set_lethal_interception`, `set_bidirectional_pacify`, `set_first_person_head_visibility` and `inject_game_event`. These are trait-default no-ops on the live backend: `adjust_world_reputation`, `follow_entity`, `guard_position`, `sandbox_scenario`, `exit_vehicle`, `set_blip`, `remove_blip` and `set_door_locked`. `PedCommand::InstructReaction` is a no-op.

**Data the live snapshot does not provide**

- **Wearables are always empty** (`WearableFlags::empty()`), `outfit_hash` is the model hash, `stamina_norm` is `1.0`, and `interior_id` and `active_weapon_hash` are `0`.
- **Never written by the live capture:** `world_reputation`, `player_cash_cents`, `time_of_day_sec`, `weather_hash`, `wanted_level`, `game_clock_sec`, `environment`, `witnesses`, `police_bolo` and `venue_tag`. The F4/F9 inspector therefore shows zero cash and Honor, and game-clock timers never fire.
- **Eleven of the 27 hooks cannot fire in the game today, and a twelfth fires only on plugin request.** The runtime never dispatches `on_input_override`, `on_physical_impact` or `on_world_event`. `on_witness_alert` needs `witnesses`, and `on_game_timer` needs the game clock. `on_pre_death`, `on_consequence_resolve` and `on_handoff` need the `LETHAL_PENDING` flag, which only the mock bridge sets. `on_actor_damaged`, `on_melee_impact` and `on_weapon_fired` have no event source on the live bridge. `on_shocking_event` fires only for an event that a plugin injects.
- **Cast state is not persisted.** The live session never calls `save_cast_sidecar`, `load_cast_sidecar` or `recover_after_load`; NPC memory, `plugin_data` and the chronicle last only as long as the process.

**Rendering and assets**

- **Custom bodies draw on DX12 only.** `custom_mesh_renderer_ready` is true only for the DX12 backend; the Vulkan overlay has no custom-mesh code. The draw is post-Present with its own depth buffer and defaults to `DebugCutawayOnly`.
- **Tier 2 deformation never reaches a native ped.** Nothing in the game's render path reads `global_deform_queue()`. The deform compute shader runs only on a custom `.bmesh` body inside the post-Present DX12 draw; the velocity and material-feedback shaders are compiled in but bound to no pipeline.
- **No `fiDevice` or streaming hook exists.** `Rage9Bridge::set_vfs_snapshot` has no caller and `33` signature entries have empty pattern lists, so mounted assets and lazy XML patches never reach the game.
- **Standalone `BacklotMenu.asi` draws nothing.** It has no render or input hook.
- **A tether is not a rope.** No RAGE rope native is bound.
- **World primitives are Lua-only.** The C-ABI vtable carries the hook ids for them and nothing else.

---

## Locked Architectural & Product Decisions

- **Identity:** Open-source (`MIT OR Apache-2.0`), single-player modding platform for Grand Theft Auto VI (RAGE 9, Windows `x86_64`) launching with a flagship Living-World showcase built strictly on Backlot's own public SDK and pack format.
- **Standalone Modularity (`backlot-menu`, `backlot-plugin-abi`, `backlot-loader`):**
  - `crates/backlot-menu` depends only on `serde` (zero dependency on `backlot-stage`, `backlot-cast`, `backlot-sdk`, `mlua`, or `glam`) and ships `include/backlot_menu.h` plus an optional standalone `crates/backlot-menu-asi` (`BacklotMenu.asi`). Modders and players who only want the Pause Menu / settings drawer do not have to install all of Backlot. Full `Backlot.asi` detects an already-loaded `BacklotMenu.asi` at runtime (or embeds `backlot-menu` via a Cargo feature flag) to avoid duplicate hosts.
  - `crates/backlot-plugin-abi` is a zero-dependency pure `#[repr(C)]` ABI crate so Rust plugin authors do not compile vendored Lua 5.4 (`mlua`) or `libloading`.
  - `crates/backlot-loader` (Stage 8) is a standalone proxy DLL loader capable of booting `BacklotMenu.asi`, `Backlot.asi`, or any third-party `.asi` module.
- **Canonical Split Storage Layout (Zero OneDrive Locks):**
  - Portable mods & packs: `<GTA6_ROOT>/Backlot/{packs,plugins}` (1-click mod archive layout).
  - Persistent player data: `%LOCALAPPDATA%\Backlot\{user,saves,logs}` (survives game/mod reinstalls and avoids `Documents\` OneDrive file locks).
- **Dual-Path Custom Animations:** Compact `.bclip` runtime pose injection for Day-1 Blender playback without third-party archive editors, alongside 100% support for native RAGE 9 `.ycd` streaming.
- **RAGE 9 Coexistence ("Observe & Layer, Never Hijack"):** Never overwrite Rockstar's native daily NPC schedules/routines; lock ambient AI only during active player scenes and release immediately. Use world-wide `RegionId` / district tags for rumors and `WorldChronicle`.
- **Self-Reliant Day-1 Tooling:** Assume zero third-party GTA VI PC modding tools at launch — ship our own proxy DLL loader, dev injector, PE/RTTI/SIMD/xref scanner, VEH crash/minidump + `try_read_mem`, x64 detour engine, runtime native/skeleton/anim-dict dumpers, and localhost Studio IPC.
- **Safety & Hygiene:** Single-player only (fail-closed three-state gate: `Unknown` → `Confirmed` after `30` clean probes → latched `Tripped`; see [`player-guide.md`](/start/player-guide/)), checksummed sidecars (native saves untouched), panic/error containment, clean teardown, and strictly Backlot-native, patent-safe terminology throughout. These are design decisions; how far each is implemented is in the status tables below and in [Known Gaps](#known-gaps).
- **Full Living-World & Scene Kernel (Neutral Foundation):** Open-source, neutral core powering both SFW and NSFW mod ecosystems without breaking GTA VI's native world realism.
- **Lean Core + Optional Extension Modules:** Keep `Backlot.asi` lean; package specialized heavy layers (`BacklotMenu`, future `BacklotAudio`, `BacklotCombat`, `BacklotVisuals`) as optional standalone modules.
- **Capability-Gated Lua + Ergonomic Native SDKs:** Lua 5.4 remains zero-I/O by default; optional declared capabilities (e.g., `localhost_ipc`) require explicit user opt-in; heavy hooks use ergonomic Rust/C++/C# SDKs.
- **RAGE 9 Appearance & Police BOLO Alignment:** First-class `WearableFlags` (hat, glasses, mask, jacket, gloves, etc.) and `PoliceBoloSnapshot` recognition matching so removing/swapping distinctive wearables seamlessly integrates with GTA VI's police description system and drives conditional animations/tags.

---

<details>
<summary>Historical Stage Archive (Stages 1–10C, Epics #17–#18)</summary>

## Completed Foundations (Stages 1–5 & Hardening)

"Completed" here means the code and its offline tests exist. From this section on, each section ends with a status table that applies the [Status Labels](#status-labels) to its rows.

- [x] **Stages 1–3 — Core Foundation:** Acyclic crate DAG (`backlot-scan`, `backlot-bridge`, `backlot-stage`, `backlot-cast`, `backlot-sdk`, `backlot-asi`, `backlot-cli`), `manifest.toml` parser/linter, N-actor `SceneRunner` + Two-Bone IK + posture BFS + `AlignmentNudgeStore`, `1Hz` `ActorSim` + `GTASIM1` checksummed sidecars, C-ABI v0.1 + Lua 5.4 sandbox, Blender 4.x/5.x add-on (`tools/blender/backlot_export.py`), Backlot Live Studio (`127.0.0.1:7878`), and dual-OS CI (`macos-latest` + `windows-latest`).
- [x] **Stage 4 (Sprints 4B & 4C) — Conditional Overrides, Camera & `Rage9Bridge`:** Conditional partial overrides (`[[overrides]]` / `PartialOverrideSpec`), spring-arm `SetCinematicCamera` / `ClearCinematicCamera`, `Rage9Bridge<O: Rage9NativeOps>` + `StubNativeOps` + `Win32Rage9Ops`, `AsiLifecycleController`, atomic `CrashRingBuffer` flush, and loader-lock-safe Windows `DllMain`.
- [x] **Stage 5 (Sprints 5A, 5B & 5C) — Multi-Pack Loader, Save/Load Recovery & UI SDK v0.2:** Dependency-ordered multi-pack loader & `PackDirWatcher` (`E0220`–`E0225`), `RuntimeHost<Rage9Bridge>` hot-reload & save/load recovery, C-ABI v0.2 declarative `UiRegistry` + Lua `host.*` UI bindings + fault-isolated `/plugins` loader, adoption-focused `README.md`, [Animator Guide](/animators/animator-guide/), and [Plugin SDK Guide](/plugins/plugin-sdk-guide/).
- [x] **Hardening Pass — Code Review Remediation (`70dda9a`):** Resolved `C1–C5`, `H1–H11`, `M1–M12`, and `L1–L2` findings (`85/85` workspace tests + `9/9` `backlot-bridge --all-features`, `0` clippy warnings).

| Part | Status | Why |
| :--- | :--- | :--- |
| Crate DAG, `manifest.toml` parser/linter, Blender add-on, Live Studio page, CI | offline-only | Build structure and offline tools. |
| `SceneRunner`, Two-Bone IK, posture graph, alignment nudges | wired-but-unverified | Solved poses are written to the game through the `crSkeleton` hook. |
| `1Hz` `ActorSim` | wired-but-unverified | Ticks inside the injected runtime; several of its inputs are never filled by the live snapshot (see [Known Gaps](#known-gaps)). |
| `GTASIM1` sidecars, save/load recovery (Stage 5) | offline-only | `save_cast_sidecar`, `load_cast_sidecar` and `recover_after_load` are called only by tests. |
| C-ABI + Lua sandbox, `UiRegistry`, `/plugins` loader | wired-but-unverified | `LiveBootstrapSession` loads plugins and Lua scripts in the game process. |
| Conditional overrides, cinematic camera (Stage 4) | wired-but-unverified | Overrides feed the pose path; the camera uses live scripted-camera natives. |
| `Rage9Bridge` + `Win32Rage9Ops`, `AsiLifecycleController`, crash ring buffer, `DllMain` | wired-but-unverified | This is the live entry path. Many `Win32Rage9Ops` methods still forward to `StubNativeOps`. |
| Multi-pack loader, `PackDirWatcher`, hot-reload | wired-but-unverified | Started by `LiveBootstrapSession`. |
| Guides, hardening-pass test counts | offline-only | Documents and offline test results. |

---

## Stage 6: SDK v0.3, Standalone `backlot-menu`, Pack Ergonomics & Repo Modularity

- [x] Extract zero-dependency `crates/backlot-plugin-abi` and update `templates/sample-plugin-rust` to depend only on `backlot-plugin-abi`.
- [x] Build standalone `crates/backlot-menu` (depends only on `serde`) + `include/backlot_menu.h` + `MenuFrontendBackend` trait (Day-1 pause drawer + future native GTA VI Pause Menu tab backend), Pause Menu settings tree, radial wheel, L2 interaction prompts, and first-boot welcome guide.
- [x] Build optional standalone `crates/backlot-menu-asi` (`BacklotMenu.asi`) and feature-gate `backlot-asi` (`menu` feature).
- [x] Upgrade Plugin SDK to C-ABI v0.3: native `register_hook`, `plugin_shutdown`, multi-actor `queue_trigger_scene`, live cast/world/UI query APIs, `OnPromptSelected` / `OnRadialSelected` callbacks, Lua parity (`host.import`, `host.get_config`), and `templates/sample-menu-mod/`.
- [x] Pack & storage ergonomics: canonical split path resolver (`<GTA6_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`), `[scenes.trigger]` & `[assets]` in `manifest.toml` + `schemas/manifest.schema.json`, pack-namespaced `bone_masks`, `plugin.toml` manifests, per-pack quarantine in `pack_loader.rs`, and non-destructive `user/overrides.toml`.
- [x] Reorganize documentation and update `README.md` + Player/Creator/mod-archive packaging guides (superseded internal handoffs later consolidated into [Universal Architecture](/contributing/architecture/)).

| Part | Status | Why |
| :--- | :--- | :--- |
| `backlot-plugin-abi` extraction, Rust template | offline-only | Crate structure and a template. |
| `backlot-menu` drawer, radial wheel, welcome guide, L2 prompts inside `Backlot.asi` | wired-but-unverified | Drawn by the overlay draw list in the injected runtime. |
| Standalone `BacklotMenu.asi` | offline-only | Exports the C menu API and `DllMain` only; it installs no render or input hook, so it draws nothing by itself. |
| C-ABI v0.3 hooks, `queue_trigger_scene`, query APIs, Lua parity | wired-but-unverified | Plugins are loaded and ticked by the live session. |
| Split storage resolver, `[scenes.trigger]`, quarantine, `user/overrides.toml` | wired-but-unverified | Used by the live bootstrap. |
| Documentation | offline-only | Documents. |

---

## Stage 7: Dual-Path Custom Animations (`.bclip`) & True 3D Bone-Space IK

- [x] Define compact binary `.bclip` keyframe format (bone track quantization, root motion, markers) and add keyframe sampling/export to `tools/blender/backlot_export.py`.
- [x] Implement runtime `.bclip` clip evaluator in `backlot-stage` and `ApplyBonePoseOverrides` command in `backlot-bridge` / `Rage9Bridge` (keeping native `.ycd` streaming 100% supported).
- [x] Upgrade Two-Bone IK to true 3D bone-space solving using `WorldSnapshot.bones`, `pole_hint_bone`, and `PropAttach` support.
- [x] Add `.bclip` round-trip tests, `backlot-cli` clip inspection/preview in Live Studio, and headless verification.

| Part | Status | Why |
| :--- | :--- | :--- |
| `.bclip` format, Blender export, round-trip tests, clip inspection | offline-only | File format and offline tools. |
| Runtime `.bclip` evaluator, `ApplyBonePoseOverrides`, 3D bone-space IK | wired-but-unverified | Bone writes through the `crSkeleton` hook, which arms only after the safety gate confirms and the skeleton layout check passes. |
| Native `.ycd` streaming, `PropAttach` | wired-but-unverified | Anim-dict and prop natives are called on the live backend. |

---

## Stage 8: Self-Reliant Day-1 RE, Loader, Crash Diagnostics & Live Studio IPC Kit

- [x] Standalone `crates/backlot-loader` proxy DLL (`version.dll` / `dinput8.dll`) that loads `Backlot.asi`, `BacklotMenu.asi`, or third-party `.asi` modules cleanly with single-player fail-closed gating.
- [x] `backlot-cli inject` Windows dev injector for fast local iteration without restarting the game.
- [x] `backlot-scan` v2: PE section tables, live `VirtualQuery` memory reader / PE dumper, SIMD AoB scanning, `.rdata` string + MSVC RTTI/vtable + `LEA`/`CALL` xref resolver.
- [x] Windows VEH + minidump crash handler, SEH-guarded `try_read_mem`, and structured file/console `tracing` subscriber writing to `%LOCALAPPDATA%\Backlot\logs`.
- [x] `backlot-native` x64 detour engine, `scrNativeCallContext` invoker, and Day-1 runtime dumpers (native hash table, live `crSkeletonData` rig dumper, anim dict table).
- [x] Localhost IPC bridge attaching **Backlot Live Studio** (`127.0.0.1:7878`) to a live game session for real-time bone/IK/scene inspection.

| Part | Status | Why |
| :--- | :--- | :--- |
| `backlot-loader` proxy DLL | wired-but-unverified | Runs in the game process. Its gate is a module and launch-flag blocklist; it cannot prove single-player by itself. |
| `backlot-cli inject` | wired-but-unverified | Injects into a running process; no recorded run. |
| `backlot-scan` v2 | wired-but-unverified | The live memory reader runs at bootstrap; the PE-dump paths are offline tools. |
| VEH + minidump handler, `try_read_mem`, log subscriber | wired-but-unverified | The crash handler is installed after the safety gate confirms, is wrapped in `catch_unwind`, and uninstalls cleanly across `#12` core reloads, though it still allocates on fatal crashes (see [Known Gaps](#known-gaps)). |
| Detour engine, `scrNativeCallContext` invoker, dumpers | wired-but-unverified | Used by the live backend. |
| Studio IPC bridge + `#12` `BacklotCore.dll` hot-reload (`live reload-core`) | live-verified | **`live-verified` (2026-12-07):** Tested live in retail Steam `RDR2.exe` Story Mode across `Gen 1 -> Gen 2 -> Gen 3` without restarting the game (`5/5` `live smoke` on all 3 generations, `dx12_readback` showing `Core Reloaded (Gen 2)` toast, `20ms` 13-slot trampoline drain, zero leaked DLLs, zero crashes), plus 3-cycle offline `LoadLibraryW`/`FreeLibrary` self-test (`backlot-asi`). |

---

## Stage 9A: Headless Living-World Core, Flagship Showcase & Modular Release Packaging

- [x] World-wide `RegionId` / district rumor propagation, `ActorStateFlags::MASKED` anonymity, and checksummed `WorldChronicle` persistence in `backlot-cast`.
- [x] Flagship Living-World pack + plugin (`showcase/living-world/`) built strictly on Backlot's public SDK v0.3 & `manifest.toml` format, verified end-to-end via `RuntimeHost`.
- [x] `backlot-cli package` staging modular release bundles (`Backlot-Core`, `BacklotMenu-Standalone`, `Backlot-LivingWorld-Showcase`, `Backlot-Creator-SDK`, and `Backlot-AllInOne-FOMOD`).

| Part | Status | Why |
| :--- | :--- | :--- |
| Rumor propagation, `MASKED` anonymity, `WorldChronicle` persistence | offline-only | The live snapshot never fills `venue_tag` or `witnesses`, and the live session never saves or loads the sidecar. |
| Living-World showcase "verified end-to-end via `RuntimeHost`" | offline-only | That verification runs on the mock bridge. |
| `backlot-cli package` | offline-only | Offline tool. |

---

## Stage 10A: Framework Engine Foundation (P0 Pack/SDK Fixes + Engine API v0.4)

- [x] Pack-namespaced `.bclip` storage, optional `anim_dict` for `.bclip`-only packs, `PackDirWatcher` `.bclip` & quarantined hot-reload, and `[scenes.trigger]` auto-registration into `UiRegistry`.
- [x] Scene catalog & tag search (`SceneSpec.tags`, `allow_combat_or_downed`, `EdgeSpec.input_action`, `ManifestSnapshot::query_scenes`, `SceneRunner::jump_to_node`), plus full `HookQueryState` (`player_handle`, `lock_on_target`, `wanted_level`, `core_meters`, `custom_meters`, `in_scene`, `scenes`, `plugin_data`).
- [x] Cast & Cosave v0.4: namespaced `plugin_data` in `GTASIM1` sidecars, real `venue_tag` district keys in witness chronicle, and plugin read/write APIs (`set_custom_meter`, `add_status_tag`, `remove_status_tag`, `get_save_data`, `set_save_data`).
- [x] Plugin ABI & Lua 5.4 SDK v0.4: `OnCustomEvent` inter-plugin pub/sub bus, `OnWitnessAlert` & `OnMenuAction` dispatch, `OnSceneStart` on plugin-triggered scenes, `host_get_core_meter` fix, native post-init UI/menu drain, and `backlot-cli conformance` `plugin_dir` fix.

| Part | Status | Why |
| :--- | :--- | :--- |
| Pack-namespaced `.bclip`, hot-reload, trigger auto-registration, scene catalog, `HookQueryState` | wired-but-unverified | Runs in the live session. `wanted_level` reads a snapshot field the live capture does not fill, and the stamina meter is a constant `1.0`. |
| Cosave v0.4 (`plugin_data` in sidecars, `venue_tag` chronicle keys, save-data APIs) | offline-only | Values live in memory only: the live session never writes or reads the sidecar. |
| `OnCustomEvent`, `OnMenuAction`, `OnSceneStart` | wired-but-unverified | Dispatched by the live runtime. |
| `OnWitnessAlert` | offline-only | Needs `WorldSnapshot.witnesses`, which the live capture never fills. |

---

## Stage 10B-1: RAGE 9 Wearables/BOLO, Declarative Entity Tagging (SPID/KID) & Conditional Animation Layer (OAR)

- [x] First-class `WearableFlags`, `PoliceBoloSnapshot` recognition matching (removing hat/glasses/mask drops police recognition), `SceneCommand::SetWearableProp`, and RAGE 9 signature placeholders (`rage_ped_wearables_mgr`, `rage_wanted_bolo_tracker`).
- [x] Declarative Entity Tagging & Distribution rules (`[[distributions]]` for ped archetypes, flags, wearables, regions) with per-tag provenance tracking (`pack_id`, `rule_id`).
- [x] Always-on Conditional Animation Layer (`[[anim_layers]]`) with nested `AND`/`OR`/`NOT` boolean condition trees, `.bclip` + native clip support, automatic yielding to active scenes, and structured `ActorLayerEvalTrace` ("why didn't my animation play?").
- [x] Lua 5.4 SDK & `RuntimeHost` integration (`host.get_entity_tags`, `host.has_entity_tag`, `host.get_wearables`, `host.get_police_bolo`, `host.set_wearable`, `host.trace_anim_layers`).

| Part | Status | Why |
| :--- | :--- | :--- |
| `WearableFlags`, `PoliceBoloSnapshot`, `SetWearableProp`, `host.get_wearables` / `get_police_bolo` / `set_wearable` | offline-only | The live snapshot reports `WearableFlags::empty()` and no BOLO; `set_wearable_prop` ends in the recording stub; the two signature placeholders are empty. |
| `[[distributions]]` tagging, `host.get_entity_tags` / `has_entity_tag` | wired-but-unverified | Evaluated on live snapshot actors. Rules that test wearables or regions see empty data. |
| `[[anim_layers]]`, `host.trace_anim_layers` | wired-but-unverified | Layer poses go through the `crSkeleton` hook. Conditions on fields the live capture does not fill never match. |

---

## Stage 10B-2A: Living-World Guardrails, Consequence Registry, VIP Identity & Vehicles

- [x] Scoped Entity Leases (`EntityLeaseRegistry`: `ObserveOnly`, `GazeAndSpeech`, `UpperBodyGesture`, `FullBodyScene`, `VehicleSeat`) with TTL, priority preemption, edge-triggered ambient AI locks, and `EmergencyReleaseMask`.
- [x] Prioritized/Weighted Consequence & Handoff Registry (`ConsequenceRegistry`) + pre-death lethal interception (`ActorStateFlags::LETHAL_PENDING`, `SceneCommand::SetLethalInterception`) + bidirectional pacification (`SceneCommand::SetBidirectionalPacify`).
- [x] Three-Tier Actor Identity (`ActorTier::{Ephemeral, Promoted, Vip}` with VIP LRU exemption & `ActorSignature`) + persistent `GameClockTimer` (`SimProposal::GameTimerFired` across time skips) + first-class `VehicleSnapshot` & `game_clock_sec` context.
- [x] ABI v0.5 (`OnPreDeath`, `OnConsequenceResolve`, `OnHandoff`, `OnGameTimer`), Lua 5.4 `host.*` APIs (`get_vehicles`, `get_game_clock`, `acquire_lease`, `release_leases`, `propose_consequence`, `set_lethal_interception`, `set_pacified`, `promote_actor_vip`, `set_game_timer`), and `RuntimeHost` integration.

| Part | Status | Why |
| :--- | :--- | :--- |
| Entity leases, ambient AI locks | wired-but-unverified | AI-lock natives are called on the live backend. |
| `ConsequenceRegistry`, lethal interception, pacification, `OnPreDeath` / `OnConsequenceResolve` / `OnHandoff` | offline-only | Only the mock bridge sets `LETHAL_PENDING`; `set_lethal_interception` and `set_bidirectional_pacify` end in the recording stub. |
| `GameClockTimer`, `OnGameTimer`, `host.get_game_clock` | offline-only | Timers need `game_clock_sec > 0`, which the live capture never sets. |
| Actor tiers / VIP identity | offline-only | In-memory only, and not persisted because the sidecar is never saved live. Weaker label chosen: no live input was traced that exercises promotion. |
| `VehicleSnapshot`, `host.get_vehicles` | wired-but-unverified | The live capture fills vehicles. |

---

## Stage 10B-2B: AddressLib, Crossmap, VEH Hardening, Profiler & Modder DX

- [x] Disk-backed `AddressLib` (`BLAL` binary + JSON + FNV-1a checksum) + `NativeCrossmap` (`BLCM` binary + text crossmap parser) + `GameTargetProfile` (`gta6_default` RAGE 9 primary target + optional `rdr2_testbed` RAGE 8 profile for pre-launch validation) + C-ABI v0.6 lookup (`resolve_address_id`, `resolve_native_hash`).
- [x] VEH crash handler hardening (lock-free atomic `VEH_SLOTS` breadcrumb ring, `attribute_crash_blame`, real `MinidumpExceptionInformation` + `RtlCaptureStackBackTrace` on Windows) + per-plugin latency profiler (`HookDispatcher::profiler_snapshot`, Studio IPC `GetProfilerStats`, `backlot-cli profile`/`addresslib`).
- [x] Centralized conflict-aware `HotkeyRegistry` (`OnHotkey = 14`, `host.register_hotkey`, C-ABI `register_hotkey`) + declarative `menu.toml` + atomic `menu_settings.json` persistence (`save_menu_settings_atomic` / `load_menu_settings`).
- [x] Ergonomic C++17 (`include/backlot_sdk.hpp`) and Rust (`templates/sample-plugin-rust/src/backlot_wrapper.rs`) wrapper SDKs + updated starter templates.

| Part | Status | Why |
| :--- | :--- | :--- |
| `AddressLib`, `NativeCrossmap`, `rdr2_testbed` profile, C-ABI lookup | wired-but-unverified | Loaded at live bootstrap. The `gta6_default` profile has no game to run against. |
| VEH hardening, crash blame, profiler | wired-but-unverified | The handler is installed after the safety gate confirms; profiler stats are served over IPC. |
| `HotkeyRegistry`, `menu.toml`, `menu_settings.json` | wired-but-unverified | Runs in the live session; key presses arrive through the overlay's key queue. |
| C++17 / Rust wrapper SDKs, templates | offline-only | Headers and templates. |

---

## Stage 10C: Post-Preview Modder DX Enhancements (In Progress)

Status table at the end of this section.

- [x] **Tiered Plugin Tick Rates & C-ABI `v0.7` (`d290c0fd`):** `HookKind::OnTickSim = 15` (hitch-clamped 20 Hz fixed-step, 10k Lua budget) & `HookKind::OnFrame = 16` (60+ Hz, capability-gated `capabilities = ["on_frame"]` for Lua, 3k budget), `ev.delta_sec`/`ev.delta_ms`/`host.get_delta_sec()`, zero-cost idle skipping (`has_active_listeners`), `Arc<HookQueryState>` sharing, per-tier profiler entries, and `I0615`/`E0615` conformance checks.
- [x] **Regional Body-Volume Retargeting, Contact Profiles, 3D Audit CLI, 3D Live Studio & 1-Click Blender UX (`72b4f68d`):** Asymmetric regional `SkeletonMetrics`, zero-offset surface IK pins, 2-iteration forearm/shin capsule push-out, `[contact_profiles]` / `[scenes.nodes.contact_anchor]` / `[[scenes.nodes.contact_rules]]` (`E0228`), rotation-only 256-track `.bclip` + `BoneMaskSpec` enforcement, `backlot-cli audit` (`E1001`–`E1007`, 4-panel SVG contact sheets), expanded `ik-probe`, overhauled offline 3D Live Studio, and 3-box 1-click Blender N-Panel.
- [x] **Named Mesh Sockets, Generic `bone_to_bone` Contact Anchors & Arbitrary Bone Lookup (`7f31c16`):** Cross-pack overridable `[sockets.<name>]` (including socket-only body-override packs, `E0203`), generic `kind = "bone_to_bone"` contact anchors honoring `allow_overlap` vs. `surface_contact`, unified `resolve_bone_id` for `FACIAL_*`/finger/custom bones (`E0229`), and 1-click Blender `Add Mesh Socket`, `Set Contact Anchor`, and `backlot_auto_contact_anchor`.
- [x] **Dual Human + AI Documentation Foundation:** Per-function Lua 5.4 API reference & Genre Cookbook ([Lua API Reference](/plugins/lua-api-reference/), [Lua Cookbook](/plugins/lua-cookbook/)), LuaLS type stubs (`types/backlot.lua`), single-file AI context bundle (`docs/llms-full.txt`), and automated zero-drift API parity + executable cookbook tests.
- [x] **Animation Architecture Phases 1–5 & Guardrails Hardening (`211094d`):** Critically damped spring inertialization (`inertialize.rs`), 30 Hz `.bclip` pose-feature matching (`pose_match.rs`), Multi-Chain Full-Body IK + 6-DoF effectors + swing-twist limits (`ik.rs`), typed `SocketKind` + sliding-axis `CorridorAlign` (`corridor.rs`) + `.bsdf` quantized local SDF grids (`local_sdf.rs`) + Blender 1-click **Bake Local SDF**, `[[contact_drivers]]` (`contact_driver.rs`), `[[spring_bones]]` (`spring_bones.rs`), non-linear `PhaseWarpProfile`, semantic `[garment_states.*]` + `LeaseScope::Appearance` (`garment.rs`), generic non-biped `RigProfile` (`rig_profile.rs`), `FirstPersonStabilizer` (`first_person.rs`), `SkeletonMetrics::from_live_world_bones`, deterministic 5-stage `evaluate_pose_layer_stack_into`, `ContentRating`, `CrSkeletonPoseView` + `RDR2_TESTBED_SIGNATURE_CHAINS` (`cr_skeleton.rs`), `create_starter_rig.py` + BVH/Mixamo-to-`.bclip` converter, `CreatorOverlayState` (`backlot-menu`), and **C-ABI `v0.8`** (`51` Lua `host.*` APIs, `19` hooks, `I0616` conformance).
- [x] **Auto-Boot Startup Self-Test (`logs/boot_selftest.json`) & Remote DevTools IPC:** Fast automatic boot check on init (< 5 ms → `%LOCALAPPDATA%\Backlot\logs\boot_selftest.json`, verifying inertializer, multi-chain IK, corridor solver, `.bsdf` 4,136-byte round-trip, spring bones, and garment registry), `GetLiveTelemetry` / `JumpToNode` / `HotReloadPacks` / `SetGarmentState` / `GetBootSelfTest` Studio IPC ops, `HookKind::OnApproachFailed = 18`, and CI-tested genre Lua cookbooks + [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/) — see [`sdk-primitives-roadmap.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/future/sdk-primitives-roadmap.md).
- [x] **In-game developer console & text prompt:** `m.console` / `m.command` with tab completion, built-ins (`help`, `mods`, `exports`, `emit`, `call`, `profile`, `selftest`, `audio`, `radio`, `quests`, `vfs`, `clear`), and `ask_text` input modals.
- [x] **Synchronous inter-mod RPC:** `export` / `call_export` alongside async `OnCustomEvent` with typed payloads, return values, and re-entrancy (`Busy`) guards (`v0.9`).
- [x] **Gameplay & spatial event diffing:** Built-in `GameEvent` triggers (`PlayerDied`, `EnteredVehicle`/`LeftVehicle`, `WeaponChanged`, `InteriorChanged`), `Zone` (sphere/box) enter/exit triggers, and entity pool created/removed hooks.
- [x] **Runtime-writable plugin settings & per-mod storage:** `settings.set` + atomic `settings.save` to per-mod `settings.toml`, plus sandboxed atomic per-mod file I/O (`read_mod_file` / `write_mod_file`).
- [x] **Signed Mod Store & CLI installer:** Signed `store/mods.toml` index (SHA-256, size, ABI version validation) + `backlot-cli install <id>`.
- [ ] **SDK Primitives, Archetype Coverage & Dual Human/AI Docs:** Full primitive expansion covering living-world social/choreographed encounters, combat/martial-arts, status/lifestyle extensions, ability/gameplay systems, and companion/economy mods (entity lifecycle, `base_signature`, appearance/decals, live scene/alignment control, social memory, micro-directing, actor-bound cosave, damage/impulse/VFX/time-scale/stat-modifiers, spatial/LOS/AoE queries, managed spawning, economy/blips/modals), plus Blender/Lua ergonomics and single-source-of-truth docs (`types/backlot.lua`, `lua-api-reference.md`, `llms-full.txt`, Genre Cookbooks) — see full specification in [`sdk-primitives-roadmap.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/future/sdk-primitives-roadmap.md).
- **Day-1 RE & Tier 0→2 Accelerator Kit:**
  - [x] Upgrade `backlot-native/src/detour.rs` with `iced-x86` instruction decoding, RIP-relative/short-branch relocation, and W^X `±2 GiB` near-trampoline allocation, plus hardened RAGE `scrNativeCallContext` (`ScrVector3` copy-back + `ScriptFiberToken`), `BoneIdMap` (`rage9` ↔ `rage8`), RAGE-to-Backlot basis helpers, and `RageMat34V` DFS `crSkeleton` propagation.
  - [x] Add `backlot-cli auto-sig <pe_dump> <rva>` and `backlot-cli dump-anchors` (10 discovery domains, `.rdata` strings, RIP xrefs, 1-hop `CALL` callees, ASLR-corrected MSVC RTTI vtables, binary `diff_struct_snapshots`) + [Discovery Playbook](/contributing/discovery-playbook/).
  - [x] Add live before/after struct-diff memory probe (`StructProbeCapture` / `StructProbeDiff`) + Studio IPC dumps (`Anchors`, `Databinding`, `Events`), `EventInterceptionPipeline`, native prompt lifecycle (`SyncNativePrompt` / `RemoveNativePrompt`), `NativeDatabindingMenuBackend` MCM backend, `InputArbiter`, and live Lua/C-ABI menu value getters.
  - [-] Ship Phase 1 live `rdr2_testbed` implementation (`Win32Rage9Ops` dual `ScriptHookRdr2`/`DirectRage` dispatch, MSVC SEH + VEH guard, dynamic DX12 `Present`/`WndProc` hook + 3D `OverlayFrameQueue`, lock-free `CrSkeletonWriteQueue`, three-state `Unknown` → `Confirmed` → `Tripped` safety gate with staged arming, and [`showcase/phase1-pocs/`](https://github.com/fallenclocks/backlot/blob/main/showcase/phase1-pocs/README.md)); **wired-but-unverified**, awaiting retail `RDR2.exe` smoke verification on Windows hardware.

| Part | Status | Why |
| :--- | :--- | :--- |
| Tiered tick rates (`OnTickSim`, `OnFrame`), C-ABI v0.7 | wired-but-unverified | Dispatched by the live runtime. |
| Regional retargeting, contact profiles, mesh sockets, `bone_to_bone` anchors, bone lookup | wired-but-unverified | All feed the pose written through the `crSkeleton` hook. |
| `backlot-cli audit`, `ik-probe`, offline 3D Live Studio, Blender panels | offline-only | Offline tools. |
| Lua reference, type stubs, `llms-full.txt`, parity tests | offline-only | Documents and offline tests. |
| Inertialization, pose matching, full-body IK, corridors, `.bsdf`, contact drivers, spring bones, phase warp, `RigProfile`, `CrSkeletonPoseView` | wired-but-unverified | Pose path through the `crSkeleton` hook. |
| Semantic `[garment_states.*]` | offline-only for the plugin call; wired-but-unverified for three action kinds | The plugin-facing `set_garment_state` records the value and answers `Unsupported`. Scene-driven `remove_category`, `wearable_state` and `component_swap` actions call RDR2 natives. |
| `FirstPersonStabilizer` head visibility | offline-only | `set_first_person_head_visibility` ends in the recording stub. |
| Starter rig, BVH/Mixamo converter | offline-only | Offline tools. |
| Boot self-test, DevTools IPC ops | wired-but-unverified | Runs at live bootstrap; no `boot_selftest.json` from a game run is committed. |
| In-game console, `ask_text` | wired-but-unverified | Drawn by the overlay in the injected runtime. |
| Synchronous inter-mod RPC, plugin settings, per-mod storage | wired-but-unverified | Runs in the live session; involves no game call. |
| Event diffing: `PlayerDied`, `EnteredVehicle` / `LeftVehicle`, zones, entity created/removed | wired-but-unverified | Diffed from fields the live capture fills. |
| Event diffing: `WeaponChanged`, `InteriorChanged` | offline-only | `active_weapon_hash` and `interior_id` are always `0` in the live capture. |
| Signed mod store, `backlot-cli install` | offline-only | Offline tool. |
| Detour engine upgrades, `scrNativeCallContext` hardening, basis helpers | wired-but-unverified | Used by the live backend. |
| `auto-sig`, `dump-anchors`, discovery playbook | offline-only | Offline tools over a PE dump. |
| Struct probe, IPC dumps, native prompt lifecycle, `InputArbiter`, menu value getters | wired-but-unverified | Runs in the live session. |
| `EventInterceptionPipeline` | offline-only for game events; wired-but-unverified for plugin-injected events | Nothing reads events out of the game (`push_inbound_event` is called only by tests). An event a plugin injects is filtered and echoed to other plugins' hooks, but the injection into the game itself ends in the recording stub. |
| `NativeDatabindingMenuBackend` | wired-but-unverified | The runtime renders the menu into databinding operations, which the live backend sends as RDR2 `DATABINDING` natives. |
| Phase 1 live `rdr2_testbed` implementation | wired-but-unverified | The row above; none of it is labelled live-verified (see [Status Labels](#status-labels)). |

---

## Epic #17: Backlot V2 Core Algorithms & Live RAGE 8/9 Parity *(Implemented offline — `dbc8ba9`; wired-but-unverified)*

The title's "Live RAGE 8/9 Parity" names the goal. The code is wired to the game through the pose path, and none of it is labelled live-verified (see [Status Labels](#status-labels)).

- [x] **Bijective `rig_calibration.json` & 62-Bone Registry (`ARCHITECTURE_V2_ALGORITHMS.md`):** Unified virtual T-pose Write -> Read -> 6-DoF Inverse identity (`< 0.1 mm` / `< 0.05 deg`), `PH_{L,R}_Hand` prop-socket basis & pivot compensation, and 62-bone `RAGE9_BIPED_V1_EXTENDED_BONES` (22 core + 2 prop sockets + 38 fingers) shared across Rust and Blender.
- [x] **General 5-Finger Grasp Synthesis (`backlot-stage::grasp`):** Hybrid synergy prior + analytic SDF bisection wrap (`CylinderWrap`, `PinchNeck`, `HandleGrip`, `PalmCup`, `< 0.04 ms/hand`, zero ML assets).
- [x] **Prioritized Whole-Body Constrained IK & Landmark Corridors (`ik.rs`, `corridor.rs`):** Task-Priority Levenberg-Marquardt DLS upper chain + analytic two-bone legs, smooth overreach ramp (`dbc8ba9`), live semantic landmarks (`face.mouth_center`, `pelvis.corridor_entry`), pre-entry funnel, and XPBD radial compliance.
- [x] **Anatomical Facial Synergies & World Perception (`facial.rs`, `facial_map.rs`, `WorldPerceptionSnapshot`):** Strict `sub1` facial sub-skeleton classification + trap exclusion, jaw/lip/cheek synergies + Tier 2 GPU `DeformFieldPod` with hard unity-scale invariant (`local_scale: None`), 60 Hz terrain rays + 10 Hz swept-sphere obstacle/affordance perception, and live QA gates (`5ff6907`).

| Part | Status | Why |
| :--- | :--- | :--- |
| `rig_calibration.json`, 62-bone registry | wired-but-unverified | Applied in the pose write path; `backlot-cli live export-rig-calibration` reads a live skeleton. The `< 0.1 mm` / `< 0.05 deg` figures are offline round-trip tests. |
| 5-finger grasp synthesis | wired-but-unverified | Evaluated in `SceneRunner`; finger bones are written through the `crSkeleton` hook. |
| Whole-body constrained IK, landmark corridors | wired-but-unverified | Same pose path. |
| Facial synergies (bone writes) | wired-but-unverified | Same pose path. `set_facial_expression` itself ends in the recording stub. |
| Tier 2 GPU `DeformFieldPod` | offline-only on native peds; wired-but-unverified on the DX12 cutaway body | Nothing in the game's render path reads `global_deform_queue()` (VS2). The fields are dispatched only for a custom `.bmesh` body in the post-Present DX12 draw. |
| World perception (terrain rays, swept-sphere affordances) | wired-but-unverified | Runs on live shape-test natives during snapshot capture. |
| "Live QA gates (`5ff6907`)" | offline-only | The gates are thresholds checked by `backlot-cli qa`; no live report is committed. |

---

## Epic #18: Backlot V2.1 Universal Custom Anatomy, Living Physics & Blender 1:1 WYSIWYG *(In Progress)*

- [x] **Stage 0 — Architecture Lock & Shared Contracts (`bfc2858`):** Locked [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](https://github.com/fallenclocks/backlot/blob/main/docs-internal/adr/ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md), standardized `@role:aux.*` orifice/spreader tokens, `CustomLandmarkSpec`, `SoftTissueProfileSpec`, anisotropic elliptical funnel fields on `SocketSpec`, `ContactArchetype`, `DEFORM_FLAG_ANISOTROPIC_ELLIPSE` on 64-byte `DeformFieldPod`, and `BclipHeader::source_pelvis_height_mm`.
- [-] **Phase A — Universal Custom Anatomy & Soft-Tissue Solver:** Open structural landmark linting, `AnatomicalSoftTissueSolver` (viscoelastic creep/rebound + Tier 0/1/2 graceful degradation), bit-matched CPU/HLSL elliptical `RadialStretch`, anisotropic pre-entry funnels + keep-out clearance hyperplanes, and XPBD soft-tissue chain collision projection.
- [-] **Phase B — Multi-Part Contact Synthesis, CoM Balance & Living Micro-Life:** `ContactArchetype` (`hand_body_wrap`, `limb_capsule_wrap`, `surface_press`, `surface_slide`, `orifice_seal`), Priority 2.5 CoM support-polygon projection + null-space self/partner collision repulsion, `inertialize.rs` dead-blend discontinuity guard, `source_pelvis_height_mm` runtime pelvis scaling, `micro_life` (`GazeArbiter`, `AffectState`, `FullChainBreathingState`), and perceived affordance staging.
- [-] **Phase C — Blender 1:1 WYSIWYG Studio:** Exact calibrated swing+roll export bijection, facial/aux local translation preservation, `source_pelvis_height_mm` header stamping, 1-click Live Calibration Pull (IPC `7879`), layered IK/FK Control Rig (`CTRL_*`), 1-click External Rig Retarget & Bake (Rigify/Mixamo/DAZ/Cascadeur/FBX), interactive 3D Viewport corridor/keep-out/landmark gizmos, preflight `< 1 mm` / `< 0.5 deg` parity check, and 1-click Live Push & Hot-Reload.
- [x] **Phase D — V2 / V2.1 Documentation & Custom-Body Developer Guide:** Authored [Custom Body Framework](/animators/custom-body-framework-guide/), upgraded [Blender Rig Spec](/animators/blender-rig-spec/), [Animator Guide](/animators/animator-guide/), [Body & Wardrobe Override Guide](/animators/body-wardrobe-override-guide/), [Universal Architecture](/contributing/architecture/), and [Roadmap](/contributing/roadmap/).
- [ ] **Phase E — Integration, Live Visual QA & Conformance Gates:** End-to-end Blender -> `.bclip` -> live RDR2/Studio round-trip verification, custom-body Tier 0/1/2 regression suite, and full workspace CI green gate.

| Part | Status | Why |
| :--- | :--- | :--- |
| Stage 0 shared contracts | offline-only | Types, schema fields and a spec. |
| Phase A CPU soft-tissue solver, funnels, keep-out planes, XPBD chain projection | wired-but-unverified | Evaluated in `SceneRunner` (Tier 0/1) and written as bone poses. |
| Phase A HLSL `RadialStretch` (Tier 2) | offline-only on native peds; wired-but-unverified on the DX12 cutaway body | No GPU deform runs in the game's renderer (VS2). The shader is dispatched only for a custom `.bmesh` body in the post-Present DX12 draw. |
| Phase B contact synthesis, CoM balance, micro-life, affordance staging | wired-but-unverified | Same pose path. |
| Phase C Blender studio (export bijection, control rig, retarget, gizmos, preflight) | offline-only | Blender-side tools. |
| Phase C Live Calibration Pull, Live Push & Hot-Reload | wired-but-unverified | Talk to the live session over IPC port `7879`. |
| Phase D documentation | offline-only | Documents. |
| Phase E | planned | Not started. This is the phase that would produce live-verified rows. |

</details>

---

## Stage 11: GTA VI PC Launch — Live Leonida Wiring & In-Game Polish (Blocked on Game Release)

- [ ] **Tier 0 (Day-1 Native Floor):** Populate core `RAGE9_SIGNATURE_CHAINS` (`scrNativeRegistrationTable`, script fiber tick, pools), dump native table, and wire `Win32Rage9Ops` so living-world & Lua gameplay plugins run immediately.
- [ ] **Tier 1 (Skeleton Pose Hook):** Hook post-animation / pre-render `crSkeleton` pose write, verify live `crSkeletonData` against `rage9_biped_v1` via Stage 8 dumpers, and activate Day-1 `.bclip` Blender playback + Two-Bone IK without `.rpf`/`.ycd` tools.
- [ ] **Tier 2 (Capability-Gated Deep Detours):** Incrementally wire `OnEntityCreated`, native RAGE 9 `CEvent` / `CShockingEventsManager` (`on_shocking_event`), `OnActorDamaged`, and `PoliceBoloSnapshot` behind `GameBridge` capability flags into `AddressLib`.
- [ ] Verify RAGE 9 bridge invariants against retail PC build: 16-byte `ScriptHandle` layout, 64-bit model / 32-bit weapon hashes, active script VM context (`run_as`) for script-owned resources, and shared outfit pool release.
- [ ] Map official Leonida district hashes, audio cues, prop hashes, and tune rumor propagation / schedule coexistence against Rockstar's ambient NPC routines.
- [ ] Wire `NativePauseMenuStubBackend` once GTA VI's native frontend/Scaleform pause tab is reverse-engineered (`DrawerMenuBackend` covers Day 1).
- [ ] Cut final signed Windows release archives (`Backlot-AllInOne-FOMOD` + standalone optional files) and publish.