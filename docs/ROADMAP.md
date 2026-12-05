# Backlot Roadmap & Stage Tracker

> **Master Spec:** See [`docs/ARCHITECTURE.md`](ARCHITECTURE.md) for the updated 4-layer Universal Game Bridge architecture, adversarial guardrails, 18-archetype mod coverage, and Phase 0–4 execution checklist.

**Baseline Commit:** `bfc2858` + **Phase 3.5, Phases A–F & Epic #17 Complete; Epic #18 (V2.1 Universal Anatomy & Blender 1:1 WYSIWYG) In Progress** (see [`ARCHITECTURE_V2_ALGORITHMS.md`](ARCHITECTURE_V2_ALGORITHMS.md), [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md), and [`ARCHITECTURE.md`](ARCHITECTURE.md))
**Master Spec:** See [`docs/ARCHITECTURE.md`](ARCHITECTURE.md) for current Phase 0–4 completion checklists, CI baselines, and Phase 1 PoCs ([`showcase/phase1-pocs/`](../showcase/phase1-pocs/README.md)).
**Status Legend:** `[x]` Done · `[-]` In Progress · `[ ]` Planned  

> **Maintenance Rule:** Update the checkboxes and baseline commit above as each stage or sprint completes so any new session can resume immediately with full context.

---

## Active Vertical Slice Epics (Core RAGE Pivot)

> Post-Present DX12 custom-mesh rendering is demoted strictly to debug/cutaway QA visualization; shipping characters, wardrobe layering, and soft-tissue deformation move natively into RAGE's G-buffer and `fiDevice` VFS (`VS2`–`VS3`), while world/law/physics behaviors stay cleanly decoupled as composable developer primitives (`VS4`). See [`docs/ARCHITECTURE.md`](ARCHITECTURE.md).

- [-] **VS1 ([#19](https://github.com/fallenclocks/backlot/issues/19)) — Slope- & Height-Invariant World Alignment, Relative Contact-Space 6-DoF IK & Orifice Penetration Response *(Core/SDK/CLI shipped; awaiting live RDR2 QA)*:** Contour-line stage placement, shared scene contact frame + differential leg IK, goal-driven relative contact-space 6-DoF IK (removing `approach_weight == 0` dead-zones), continuous orifice/penetration mesh response, Dual-Quaternion Skinning (`DQS`), direct IPC scene controls, and `±25 cm` slope / `0.85x–1.15x` height QA gates.
- [-] **VS2 ([#20](https://github.com/fallenclocks/backlot/issues/20)) — Native RAGE G-Buffer GPU Soft-Tissue Deformation *(Core Shaders/Velocity/Entity-Ptr/Cutaway-Policy shipped; awaiting live RDR2 QA)*:** Intercept RAGE's DX12 ped skinning / G-buffer submission to run `backlot_tier2_deform.hlsl` directly on native character meshes with full game depth occlusion, shadows, and PBR lighting (`docs/native-deformation-and-rendering.md`).
- [-] **VS3 ([#21](https://github.com/fallenclocks/backlot/issues/21)) — Live `fiDevice` VFS, Native Clothes-Over-Body Layering & Dynamic NPC Modular Anatomy Grafting *(Core VFS/MetaPed/Squash/Mask/NPC-Graft shipped; awaiting live RDR2 QA)*:** Live `fiDevice` `.ydd`/`.yft`/`.ytd` streaming, `GarmentActionKind` wardrobe layering, dynamic `lowr`/`uppr` NPC surface probing, skin-matched modular grafts, and GTA VI native zero-graft binding.
- [-] **VS4 ([#22](https://github.com/fallenclocks/backlot/issues/22)) — Composable RAGE World, Physics (Euphoria) & Event Primitives SDK *(Core/SDK/Lua/Docs shipped; awaiting live RDR2 QA)*:** Platform primitives (`CFragInstNM`, `CEvent`/`CShockingEvents`, `CWanted`, weather/lighting/interior queries, and scene handoff hooks) exposed via C-ABI + Lua 5.4 `host.*` so modders compose custom reactions cleanly (`docs/rage-world-primitives-sdk.md`).

### Next-Gen Tiered Future Epics (Execution Order: `VS1–VS4` -> `T1A–T1B` -> `T2A–T2B` -> `T3`)

- [-] **T1A ([#23](https://github.com/fallenclocks/backlot/issues/23)) — Interaction-Mesh Retargeting & Geometry-First Environmental Affordances *(Core/SDK/CLI shipped; awaiting live RDR2 QA)*:** ~15–30 node Laplacian spatial topology graph + `< 0.2 ms` Havok raycast primitive scanner (`Wall`, `Cylinder`, `Ledge`, `Seat`, `Prone`, `Slope`, `Vehicle`) so one `.bclip` fits any body build and any prop/tree/pipe radius on **100% native vanilla bodies**.
- [-] **T1B ([#24](https://github.com/fallenclocks/backlot/issues/24)) — Contact-Preserving Auto-Transitions & Anti-Looping Procedural Life Engine *(Core/SDK/CLI shipped; awaiting live RDR2 QA)*:** Collision-free limb relocation arcs keeping shared contacts anchored + non-periodic breathing tempo drift, weight shifts, re-grips, and exertion tremors on **100% native vanilla bodies**.
- [-] **T2A ([#25](https://github.com/fallenclocks/backlot/issues/25)) — Biomechanical Tension-to-Shader Micro-Material Feedback *(Core/SDK/CLI/HLSL shipped; awaiting live RDR2 QA)*:** Strain-driven G-buffer micro-wrinkle normals, subsurface flush/blanching, and localized moisture roughness inside VS2's native GPU deformer (**100% native & custom**).
- [-] **T2B ([#26](https://github.com/fallenclocks/backlot/issues/26)) — Live Physics-Coupled Direct Touch & Bidirectional Momentum Transfer *(Core/C-ABI v0.10/Lua/IPC/CLI shipped; awaiting live RDR2 QA)*:** Interactive mid-scene grabbing/pulling + inter-actor spring/cloth/hair/Euphoria momentum transfer + RAGE rope/XPBD tethers (**100% native**).
- [-] **T3 ([#27](https://github.com/fallenclocks/backlot/issues/27)) — Zero-Friction Creator Ecosystem & Nexus/MO2 Readiness *(Core/CLI/Docs shipped; awaiting live RDR2 QA)*:** *(After VS1–VS4 & Tier 1/2 core proven live)* In-game Live Pose/Spline Composer, `import-motion` contact-aware retargeter, and USVFS/Nexus/MO2/Vortex load-order hardening.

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
- **Safety & Hygiene:** Single-player only (fail-closed anti-cheat/Online gate), checksummed sidecars (native saves untouched), panic/error containment, clean teardown, and strictly Backlot-native, patent-safe terminology throughout.
- **Full Living-World & Scene Kernel (Neutral Foundation):** Open-source, neutral core powering both SFW and NSFW mod ecosystems without breaking GTA VI's native world realism.
- **Lean Core + Optional Extension Modules:** Keep `Backlot.asi` lean; package specialized heavy layers (`BacklotMenu`, future `BacklotAudio`, `BacklotCombat`, `BacklotVisuals`) as optional standalone modules.
- **Capability-Gated Lua + Ergonomic Native SDKs:** Lua 5.4 remains zero-I/O by default; optional declared capabilities (e.g., `localhost_ipc`) require explicit user opt-in; heavy hooks use ergonomic Rust/C++/C# SDKs.
- **RAGE 9 Appearance & Police BOLO Alignment:** First-class `WearableFlags` (hat, glasses, mask, jacket, gloves, etc.) and `PoliceBoloSnapshot` recognition matching so removing/swapping distinctive wearables seamlessly integrates with GTA VI's police description system and drives conditional animations/tags.

---

## Completed Foundations (Stages 1–5 & Hardening)

- [x] **Stages 1–3 — Core Foundation:** Acyclic crate DAG (`backlot-scan`, `backlot-bridge`, `backlot-stage`, `backlot-cast`, `backlot-sdk`, `backlot-asi`, `backlot-cli`), `manifest.toml` parser/linter, N-actor `SceneRunner` + Two-Bone IK + posture BFS + `AlignmentNudgeStore`, `1Hz` `ActorSim` + `GTASIM1` checksummed sidecars, C-ABI v0.1 + Lua 5.4 sandbox, Blender 4.x/5.x add-on (`tools/blender/backlot_export.py`), Backlot Live Studio (`127.0.0.1:7878`), and dual-OS CI (`macos-latest` + `windows-latest`).
- [x] **Stage 4 (Sprints 4B & 4C) — Conditional Overrides, Camera & `Rage9Bridge`:** Conditional partial overrides (`[[overrides]]` / `PartialOverrideSpec`), spring-arm `SetCinematicCamera` / `ClearCinematicCamera`, `Rage9Bridge<O: Rage9NativeOps>` + `StubNativeOps` + `Win32Rage9Ops`, `AsiLifecycleController`, atomic `CrashRingBuffer` flush, and loader-lock-safe Windows `DllMain`.
- [x] **Stage 5 (Sprints 5A, 5B & 5C) — Multi-Pack Loader, Save/Load Recovery & UI SDK v0.2:** Dependency-ordered multi-pack loader & `PackDirWatcher` (`E0220`–`E0225`), `RuntimeHost<Rage9Bridge>` hot-reload & save/load recovery, C-ABI v0.2 declarative `UiRegistry` + Lua `host.*` UI bindings + fault-isolated `/plugins` loader, adoption-focused `README.md`, `docs/animator-guide.md`, and `docs/plugin-sdk-guide.md`.
- [x] **Hardening Pass — Code Review Remediation (`70dda9a`):** Resolved `C1–C5`, `H1–H11`, `M1–M12`, and `L1–L2` findings (`85/85` workspace tests + `9/9` `backlot-bridge --all-features`, `0` clippy warnings).

---

## Stage 6: SDK v0.3, Standalone `backlot-menu`, Pack Ergonomics & Repo Modularity

- [x] Extract zero-dependency `crates/backlot-plugin-abi` and update `templates/sample-plugin-rust` to depend only on `backlot-plugin-abi`.
- [x] Build standalone `crates/backlot-menu` (depends only on `serde`) + `include/backlot_menu.h` + `MenuFrontendBackend` trait (Day-1 pause drawer + future native GTA VI Pause Menu tab backend), Pause Menu settings tree, radial wheel, L2 interaction prompts, and first-boot welcome guide.
- [x] Build optional standalone `crates/backlot-menu-asi` (`BacklotMenu.asi`) and feature-gate `backlot-asi` (`menu` feature).
- [x] Upgrade Plugin SDK to C-ABI v0.3: native `register_hook`, `plugin_shutdown`, multi-actor `queue_trigger_scene`, live cast/world/UI query APIs, `OnPromptSelected` / `OnRadialSelected` callbacks, Lua parity (`host.import`, `host.get_config`), and `templates/sample-menu-mod/`.
- [x] Pack & storage ergonomics: canonical split path resolver (`<GTA6_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`), `[scenes.trigger]` & `[assets]` in `manifest.toml` + `schemas/manifest.schema.json`, pack-namespaced `bone_masks`, `plugin.toml` manifests, per-pack quarantine in `pack_loader.rs`, and non-destructive `user/overrides.toml`.
- [x] Reorganize documentation and update `README.md` + Player/Creator/mod-archive packaging guides (superseded internal handoffs later consolidated into [`docs/ARCHITECTURE.md`](ARCHITECTURE.md)).

---

## Stage 7: Dual-Path Custom Animations (`.bclip`) & True 3D Bone-Space IK

- [x] Define compact binary `.bclip` keyframe format (bone track quantization, root motion, markers) and add keyframe sampling/export to `tools/blender/backlot_export.py`.
- [x] Implement runtime `.bclip` clip evaluator in `backlot-stage` and `ApplyBonePoseOverrides` command in `backlot-bridge` / `Rage9Bridge` (keeping native `.ycd` streaming 100% supported).
- [x] Upgrade Two-Bone IK to true 3D bone-space solving using `WorldSnapshot.bones`, `pole_hint_bone`, and `PropAttach` support.
- [x] Add `.bclip` round-trip tests, `backlot-cli` clip inspection/preview in Live Studio, and headless verification.

---

## Stage 8: Self-Reliant Day-1 RE, Loader, Crash Diagnostics & Live Studio IPC Kit

- [x] Standalone `crates/backlot-loader` proxy DLL (`version.dll` / `dinput8.dll`) that loads `Backlot.asi`, `BacklotMenu.asi`, or third-party `.asi` modules cleanly with single-player fail-closed gating.
- [x] `backlot-cli inject` Windows dev injector for fast local iteration without restarting the game.
- [x] `backlot-scan` v2: PE section tables, live `VirtualQuery` memory reader / PE dumper, SIMD AoB scanning, `.rdata` string + MSVC RTTI/vtable + `LEA`/`CALL` xref resolver.
- [x] Windows VEH + minidump crash handler, SEH-guarded `try_read_mem`, and structured file/console `tracing` subscriber writing to `%LOCALAPPDATA%\Backlot\logs`.
- [x] `backlot-native` x64 detour engine, `scrNativeCallContext` invoker, and Day-1 runtime dumpers (native hash table, live `crSkeletonData` rig dumper, anim dict table).
- [x] Localhost IPC bridge attaching **Backlot Live Studio** (`127.0.0.1:7878`) to a live game session for real-time bone/IK/scene inspection.

---

## Stage 9A: Headless Living-World Core, Flagship Showcase & Modular Release Packaging

- [x] World-wide `RegionId` / district rumor propagation, `ActorStateFlags::MASKED` anonymity, and checksummed `WorldChronicle` persistence in `backlot-cast`.
- [x] Flagship Living-World pack + plugin (`showcase/living-world/`) built strictly on Backlot's public SDK v0.3 & `manifest.toml` format, verified end-to-end via `RuntimeHost`.
- [x] `backlot-cli package` staging modular release bundles (`Backlot-Core`, `BacklotMenu-Standalone`, `Backlot-LivingWorld-Showcase`, `Backlot-Creator-SDK`, and `Backlot-AllInOne-FOMOD`).

---

## Stage 10A: Framework Engine Foundation (P0 Pack/SDK Fixes + Engine API v0.4)

- [x] Pack-namespaced `.bclip` storage, optional `anim_dict` for `.bclip`-only packs, `PackDirWatcher` `.bclip` & quarantined hot-reload, and `[scenes.trigger]` auto-registration into `UiRegistry`.
- [x] Scene catalog & tag search (`SceneSpec.tags`, `allow_combat_or_downed`, `EdgeSpec.input_action`, `ManifestSnapshot::query_scenes`, `SceneRunner::jump_to_node`), plus full `HookQueryState` (`player_handle`, `lock_on_target`, `wanted_level`, `core_meters`, `custom_meters`, `in_scene`, `scenes`, `plugin_data`).
- [x] Cast & Cosave v0.4: namespaced `plugin_data` in `GTASIM1` sidecars, real `venue_tag` district keys in witness chronicle, and plugin read/write APIs (`set_custom_meter`, `add_status_tag`, `remove_status_tag`, `get_save_data`, `set_save_data`).
- [x] Plugin ABI & Lua 5.4 SDK v0.4: `OnCustomEvent` inter-plugin pub/sub bus, `OnWitnessAlert` & `OnMenuAction` dispatch, `OnSceneStart` on plugin-triggered scenes, `host_get_core_meter` fix, native post-init UI/menu drain, and `backlot-cli conformance` `plugin_dir` fix.

---

## Stage 10B-1: RAGE 9 Wearables/BOLO, Declarative Entity Tagging (SPID/KID) & Conditional Animation Layer (OAR)

- [x] First-class `WearableFlags`, `PoliceBoloSnapshot` recognition matching (removing hat/glasses/mask drops police recognition), `SceneCommand::SetWearableProp`, and RAGE 9 signature placeholders (`rage_ped_wearables_mgr`, `rage_wanted_bolo_tracker`).
- [x] Declarative Entity Tagging & Distribution rules (`[[distributions]]` for ped archetypes, flags, wearables, regions) with per-tag provenance tracking (`pack_id`, `rule_id`).
- [x] Always-on Conditional Animation Layer (`[[anim_layers]]`) with nested `AND`/`OR`/`NOT` boolean condition trees, `.bclip` + native clip support, automatic yielding to active scenes, and structured `ActorLayerEvalTrace` ("why didn't my animation play?").
- [x] Lua 5.4 SDK & `RuntimeHost` integration (`host.get_entity_tags`, `host.has_entity_tag`, `host.get_wearables`, `host.get_police_bolo`, `host.set_wearable`, `host.trace_anim_layers`).

---

## Stage 10B-2A: Living-World Guardrails, Consequence Registry, VIP Identity & Vehicles

- [x] Scoped Entity Leases (`EntityLeaseRegistry`: `ObserveOnly`, `GazeAndSpeech`, `UpperBodyGesture`, `FullBodyScene`, `VehicleSeat`) with TTL, priority preemption, edge-triggered ambient AI locks, and `EmergencyReleaseMask`.
- [x] Prioritized/Weighted Consequence & Handoff Registry (`ConsequenceRegistry`) + pre-death lethal interception (`ActorStateFlags::LETHAL_PENDING`, `SceneCommand::SetLethalInterception`) + bidirectional pacification (`SceneCommand::SetBidirectionalPacify`).
- [x] Three-Tier Actor Identity (`ActorTier::{Ephemeral, Promoted, Vip}` with VIP LRU exemption & `ActorSignature`) + persistent `GameClockTimer` (`SimProposal::GameTimerFired` across time skips) + first-class `VehicleSnapshot` & `game_clock_sec` context.
- [x] ABI v0.5 (`OnPreDeath`, `OnConsequenceResolve`, `OnHandoff`, `OnGameTimer`), Lua 5.4 `host.*` APIs (`get_vehicles`, `get_game_clock`, `acquire_lease`, `release_leases`, `propose_consequence`, `set_lethal_interception`, `set_pacified`, `promote_actor_vip`, `set_game_timer`), and `RuntimeHost` integration.

---

## Stage 10B-2B: AddressLib, Crossmap, VEH Hardening, Profiler & Modder DX

- [x] Disk-backed `AddressLib` (`BLAL` binary + JSON + FNV-1a checksum) + `NativeCrossmap` (`BLCM` binary + text crossmap parser) + `GameTargetProfile` (`gta6_default` RAGE 9 primary target + optional `rdr2_testbed` RAGE 8 profile for pre-launch validation) + C-ABI v0.6 lookup (`resolve_address_id`, `resolve_native_hash`).
- [x] VEH crash handler hardening (lock-free atomic `VEH_SLOTS` breadcrumb ring, `attribute_crash_blame`, real `MinidumpExceptionInformation` + `RtlCaptureStackBackTrace` on Windows) + per-plugin latency profiler (`HookDispatcher::profiler_snapshot`, Studio IPC `GetProfilerStats`, `backlot-cli profile`/`addresslib`).
- [x] Centralized conflict-aware `HotkeyRegistry` (`OnHotkey = 14`, `host.register_hotkey`, C-ABI `register_hotkey`) + declarative `menu.toml` + atomic `menu_settings.json` persistence (`save_menu_settings_atomic` / `load_menu_settings`).
- [x] Ergonomic C++17 (`include/backlot_sdk.hpp`) and Rust (`templates/sample-plugin-rust/src/backlot_wrapper.rs`) wrapper SDKs + updated starter templates.

---

## Stage 10C: Post-Preview Modder DX Enhancements (In Progress)

- [x] **Tiered Plugin Tick Rates & C-ABI `v0.7` (`d290c0fd`):** `HookKind::OnTickSim = 15` (hitch-clamped 20 Hz fixed-step, 10k Lua budget) & `HookKind::OnFrame = 16` (60+ Hz, capability-gated `capabilities = ["on_frame"]` for Lua, 3k budget), `ev.delta_sec`/`ev.delta_ms`/`host.get_delta_sec()`, zero-cost idle skipping (`has_active_listeners`), `Arc<HookQueryState>` sharing, per-tier profiler entries, and `I0615`/`E0615` conformance checks.
- [x] **Regional Body-Volume Retargeting, Contact Profiles, 3D Audit CLI, 3D Live Studio & 1-Click Blender UX (`72b4f68d`):** Asymmetric regional `SkeletonMetrics`, zero-offset surface IK pins, 2-iteration forearm/shin capsule push-out, `[contact_profiles]` / `[scenes.nodes.contact_anchor]` / `[[scenes.nodes.contact_rules]]` (`E0228`), rotation-only 256-track `.bclip` + `BoneMaskSpec` enforcement, `backlot-cli audit` (`E1001`–`E1007`, 4-panel SVG contact sheets), expanded `ik-probe`, overhauled offline 3D Live Studio, and 3-box 1-click Blender N-Panel.
- [x] **Named Mesh Sockets, Generic `bone_to_bone` Contact Anchors & Arbitrary Bone Lookup (`7f31c16`):** Cross-pack overridable `[sockets.<name>]` (including socket-only body-override packs, `E0203`), generic `kind = "bone_to_bone"` contact anchors honoring `allow_overlap` vs. `surface_contact`, unified `resolve_bone_id` for `FACIAL_*`/finger/custom bones (`E0229`), and 1-click Blender `Add Mesh Socket`, `Set Contact Anchor`, and `backlot_auto_contact_anchor`.
- [x] **Dual Human + AI Documentation Foundation:** Per-function Lua 5.4 API reference & 6-recipe Genre Cookbook (`docs/lua-api-reference.md`), LuaLS type stubs (`types/backlot.lua`), single-file AI context bundle (`docs/llms-full.txt`), and automated zero-drift API parity + executable cookbook tests.
- [x] **Animation Architecture Phases 1–5 & Guardrails Hardening (`211094d`):** Critically damped spring inertialization (`inertialize.rs`), 30 Hz `.bclip` pose-feature matching (`pose_match.rs`), Multi-Chain Full-Body IK + 6-DoF effectors + swing-twist limits (`ik.rs`), typed `SocketKind` + sliding-axis `CorridorAlign` (`corridor.rs`) + `.bsdf` quantized local SDF grids (`local_sdf.rs`) + Blender 1-click **Bake Local SDF**, `[[contact_drivers]]` (`contact_driver.rs`), `[[spring_bones]]` (`spring_bones.rs`), non-linear `PhaseWarpProfile`, semantic `[garment_states.*]` + `LeaseScope::Appearance` (`garment.rs`), generic non-biped `RigProfile` (`rig_profile.rs`), `FirstPersonStabilizer` (`first_person.rs`), `SkeletonMetrics::from_live_world_bones`, deterministic 5-stage `evaluate_pose_layer_stack_into`, `ContentRating`, `CrSkeletonPoseView` + `RDR2_TESTBED_SIGNATURE_CHAINS` (`cr_skeleton.rs`), `create_starter_rig.py` + BVH/Mixamo-to-`.bclip` converter, `CreatorOverlayState` (`backlot-menu`), and **C-ABI `v0.8`** (`51` Lua `host.*` APIs, `19` hooks, `I0616` conformance).
- [x] **Auto-Boot Startup Self-Test (`logs/boot_selftest.json`) & Remote DevTools IPC:** Fast automatic boot check on init (< 5 ms → `%LOCALAPPDATA%\Backlot\logs\boot_selftest.json`, verifying inertializer, multi-chain IK, corridor solver, `.bsdf` 4,136-byte round-trip, spring bones, and garment registry), `GetLiveTelemetry` / `JumpToNode` / `HotReloadPacks` / `SetGarmentState` / `GetBootSelfTest` Studio IPC ops, `HookKind::OnApproachFailed = 18`, and 4 CI-tested genre Lua cookbooks + [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md) — see [`docs/sdk-primitives-roadmap.md`](sdk-primitives-roadmap.md).
- [x] **In-game developer console & text prompt:** `m.console` / `m.command` with tab completion, built-ins (`help`, `mods`, `exports`, `emit`, `call`, `profile`, `selftest`, `audio`, `radio`, `quests`, `vfs`, `clear`), and `ask_text` input modals.
- [x] **Synchronous inter-mod RPC:** `export` / `call_export` alongside async `OnCustomEvent` with typed payloads, return values, and re-entrancy (`Busy`) guards (`v0.9`).
- [x] **Gameplay & spatial event diffing:** Built-in `GameEvent` triggers (`PlayerDied`, `EnteredVehicle`/`LeftVehicle`, `WeaponChanged`, `InteriorChanged`), `Zone` (sphere/box) enter/exit triggers, and entity pool created/removed hooks.
- [x] **Runtime-writable plugin settings & per-mod storage:** `settings.set` + atomic `settings.save` to per-mod `settings.toml`, plus sandboxed atomic per-mod file I/O (`read_mod_file` / `write_mod_file`).
- [x] **Signed Mod Store & CLI installer:** Signed `store/mods.toml` index (SHA-256, size, ABI version validation) + `backlot-cli install <id>`.
- [ ] **SDK Primitives, Archetype Coverage & Dual Human/AI Docs:** Full primitive expansion covering living-world social/choreographed encounters, combat/martial-arts, status/lifestyle extensions, ability/gameplay systems, and companion/economy mods (entity lifecycle, `base_signature`, appearance/decals, live scene/alignment control, social memory, micro-directing, actor-bound cosave, damage/impulse/VFX/time-scale/stat-modifiers, spatial/LOS/AoE queries, managed spawning, economy/blips/modals), plus Blender/Lua ergonomics and single-source-of-truth docs (`types/backlot.lua`, `api-reference.md`, `llms-full.txt`, Genre Cookbooks) — see full specification in [`docs/sdk-primitives-roadmap.md`](sdk-primitives-roadmap.md).
- **Day-1 RE & Tier 0→2 Accelerator Kit:**
  - [x] Upgrade `backlot-native/src/detour.rs` with `iced-x86` instruction decoding, RIP-relative/short-branch relocation, and W^X `±2 GiB` near-trampoline allocation, plus hardened RAGE `scrNativeCallContext` (`ScrVector3` copy-back + `ScriptFiberToken`), `BoneIdMap` (`rage9` ↔ `rage8`), RAGE-to-Backlot basis helpers, and `RageMat34V` DFS `crSkeleton` propagation.
  - [x] Add `backlot-cli auto-sig <pe_dump> <rva>` and `backlot-cli dump-anchors` (10 discovery domains, `.rdata` strings, RIP xrefs, 1-hop `CALL` callees, ASLR-corrected MSVC RTTI vtables, binary `diff_struct_snapshots`) + [`docs/DISCOVERY_PLAYBOOK.md`](DISCOVERY_PLAYBOOK.md).
  - [x] Add live before/after struct-diff memory probe (`StructProbeCapture` / `StructProbeDiff`) + Studio IPC dumps (`Anchors`, `Databinding`, `Events`), `EventInterceptionPipeline`, native prompt lifecycle (`SyncNativePrompt` / `RemoveNativePrompt`), `NativeDatabindingMenuBackend` MCM backend, `InputArbiter`, and live Lua/C-ABI menu value getters.
  - [-] Ship Phase 1 live `rdr2_testbed` implementation (`Win32Rage9Ops` dual `ScriptHookRdr2`/`DirectRage` dispatch, MSVC SEH + VEH guard, dynamic DX12 `Present`/`WndProc` hook + 3D `OverlayFrameQueue`, lock-free `CrSkeletonWriteQueue`, continuous AC/Online gate, and [`showcase/phase1-pocs/`](../showcase/phase1-pocs/README.md)); awaiting retail `RDR2.exe` smoke verification on Windows hardware.

---

## Epic #17: Backlot V2 Core Algorithms & Live RAGE 8/9 Parity *(Complete — `dbc8ba9`)*

- [x] **Bijective `rig_calibration.json` & 62-Bone Registry (`ARCHITECTURE_V2_ALGORITHMS.md`):** Unified virtual T-pose Write -> Read -> 6-DoF Inverse identity (`< 0.1 mm` / `< 0.05 deg`), `PH_{L,R}_Hand` prop-socket basis & pivot compensation, and 62-bone `RAGE9_BIPED_V1_EXTENDED_BONES` (22 core + 2 prop sockets + 38 fingers) shared across Rust and Blender.
- [x] **General 5-Finger Grasp Synthesis (`backlot-stage::grasp`):** Hybrid synergy prior + analytic SDF bisection wrap (`CylinderWrap`, `PinchNeck`, `HandleGrip`, `PalmCup`, `< 0.04 ms/hand`, zero ML assets).
- [x] **Prioritized Whole-Body Constrained IK & Landmark Corridors (`ik.rs`, `corridor.rs`):** Task-Priority Levenberg-Marquardt DLS upper chain + analytic two-bone legs, smooth overreach ramp (`dbc8ba9`), live semantic landmarks (`face.mouth_center`, `pelvis.corridor_entry`), pre-entry funnel, and XPBD radial compliance.
- [x] **Anatomical Facial Synergies & World Perception (`facial.rs`, `facial_map.rs`, `WorldPerceptionSnapshot`):** Strict `sub1` facial sub-skeleton classification + trap exclusion, jaw/lip/cheek synergies + Tier 2 GPU `DeformFieldPod` with hard unity-scale invariant (`local_scale: None`), 60 Hz terrain rays + 10 Hz swept-sphere obstacle/affordance perception, and live QA gates (`5ff6907`).

---

## Epic #18: Backlot V2.1 Universal Custom Anatomy, Living Physics & Blender 1:1 WYSIWYG *(In Progress)*

- [x] **Stage 0 — Architecture Lock & Shared Contracts (`bfc2858`):** Locked [`ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md`](ARCHITECTURE_V2_1_UNIVERSAL_ANATOMY.md), standardized `@role:aux.*` orifice/spreader tokens, `CustomLandmarkSpec`, `SoftTissueProfileSpec`, anisotropic elliptical funnel fields on `SocketSpec`, `ContactArchetype`, `DEFORM_FLAG_ANISOTROPIC_ELLIPSE` on 64-byte `DeformFieldPod`, and `BclipHeader::source_pelvis_height_mm`.
- [-] **Phase A — Universal Custom Anatomy & Soft-Tissue Solver:** Open structural landmark linting, `AnatomicalSoftTissueSolver` (viscoelastic creep/rebound + Tier 0/1/2 graceful degradation), bit-matched CPU/HLSL elliptical `RadialStretch`, anisotropic pre-entry funnels + keep-out clearance hyperplanes, and XPBD soft-tissue chain collision projection.
- [-] **Phase B — Multi-Part Contact Synthesis, CoM Balance & Living Micro-Life:** `ContactArchetype` (`hand_body_wrap`, `limb_capsule_wrap`, `surface_press`, `surface_slide`, `orifice_seal`), Priority 2.5 CoM support-polygon projection + null-space self/partner collision repulsion, `inertialize.rs` dead-blend discontinuity guard, `source_pelvis_height_mm` runtime pelvis scaling, `micro_life` (`GazeArbiter`, `AffectState`, `FullChainBreathingState`), and perceived affordance staging.
- [-] **Phase C — Blender 1:1 WYSIWYG Studio:** Exact calibrated swing+roll export bijection, facial/aux local translation preservation, `source_pelvis_height_mm` header stamping, 1-click Live Calibration Pull (IPC `7879`), layered IK/FK Control Rig (`CTRL_*`), 1-click External Rig Retarget & Bake (Rigify/Mixamo/DAZ/Cascadeur/FBX), interactive 3D Viewport corridor/keep-out/landmark gizmos, preflight `< 1 mm` / `< 0.5 deg` parity check, and 1-click Live Push & Hot-Reload.
- [x] **Phase D — V2 / V2.1 Documentation & Custom-Body Developer Guide:** Authored [`custom-body-framework-guide.md`](custom-body-framework-guide.md), upgraded [`BLENDER_RIG_SPEC.md`](BLENDER_RIG_SPEC.md), [`animator-guide.md`](animator-guide.md), [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md), [`ARCHITECTURE.md`](ARCHITECTURE.md), [`SUMMARY.md`](SUMMARY.md), and [`ROADMAP.md`](ROADMAP.md).
- [ ] **Phase E — Integration, Live Visual QA & Conformance Gates:** End-to-end Blender -> `.bclip` -> live RDR2/Studio round-trip verification, custom-body Tier 0/1/2 regression suite, and full workspace CI green gate.

---

## Stage 11: GTA VI PC Launch — Live Leonida Wiring & In-Game Polish (Blocked on Game Release)

- [ ] **Tier 0 (Day-1 Native Floor):** Populate core `RAGE9_SIGNATURE_CHAINS` (`scrNativeRegistrationTable`, script fiber tick, pools), dump native table, and wire `Win32Rage9Ops` so living-world & Lua gameplay plugins run immediately.
- [ ] **Tier 1 (Skeleton Pose Hook):** Hook post-animation / pre-render `crSkeleton` pose write, verify live `crSkeletonData` against `rage9_biped_v1` via Stage 8 dumpers, and activate Day-1 `.bclip` Blender playback + Two-Bone IK without `.rpf`/`.ycd` tools.
- [ ] **Tier 2 (Capability-Gated Deep Detours):** Incrementally wire `OnEntityCreated`, native RAGE 9 `CEvent` / `CShockingEventsManager` (`on_shocking_event`), `OnActorDamaged`, and `PoliceBoloSnapshot` behind `GameBridge` capability flags into `AddressLib`.
- [ ] Verify RAGE 9 bridge invariants against retail PC build: 16-byte `ScriptHandle` layout, 64-bit model / 32-bit weapon hashes, active script VM context (`run_as`) for script-owned resources, and shared outfit pool release.
- [ ] Map official Leonida district hashes, audio cues, prop hashes, and tune rumor propagation / schedule coexistence against Rockstar's ambient NPC routines.
- [ ] Wire `NativePauseMenuStubBackend` once GTA VI's native frontend/Scaleform pause tab is reverse-engineered (`DrawerMenuBackend` covers Day 1).
- [ ] Cut final signed Windows release archives (`Backlot-AllInOne-FOMOD` + standalone optional files) and publish.
