# Changelog

All notable changes to Backlot are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0-preview.6] - 2026-11-30

### Added
- **Day-1 RE & Discovery Kit (`backlot-scan`, `backlot-cli`, `docs/DISCOVERY_PLAYBOOK.md`):**
  - Added `iced-x86` (`1.22.0`) PE analysis, `synthesize_unique_signature` (`backlot-cli auto-sig`), 10-domain `scan_pe_anchors` (`backlot-cli dump-anchors` with `.rdata` strings, RIP `LEA`/`MOV`/`CMP`/`CALL`/`JMP` xrefs, 1-hop `CALL` callees, and ASLR-relocated MSVC RTTI vtables), `1 GiB` `MAX_PE_DUMP_BYTES`, and binary `diff_struct_snapshots`.
- **Deep Interception & Injection Core (`backlot-native`, `backlot-bridge`, `backlot-asi`):**
  - Replaced hand-coded x64 length decoding with `iced-x86` `Decoder` + `BlockEncoder` relocation and W^X `±1.75 GiB` near-trampoline allocation (`detour::win32`).
  - Hardened RAGE `scrNativeCallContext` offsets (`+0x20` / `+0x40` / `+0x80`), 24-byte `ScrVector3` copy-back, `ScriptFiberToken`, `NativeStringArena`, `BoneIdMap` (`rage8` ↔ `rage9`), RAGE↔Backlot `basis` transforms, and `RageMat34V` DFS `crSkeleton` propagation.
  - Added `EventInterceptionPipeline`, `RuntimeSnifferLog`, `AnimStringRegistry`, 5 new `SceneCommand` variants (`InjectGameEvent`, `SetActorRootTransform`, `SuppressGameControls`, `SyncNativePrompt`, `RemoveNativePrompt`), Studio IPC `StructProbeCapture`/`StructProbeDiff` + `DumpKind::{Anchors, Databinding, Events}`, and lock-free `veh_handler` diagnostics.
- **Native Prompts, MCM Backend & Live Menu Getters (`backlot-menu`, `backlot-menu-asi`, `backlot-sdk`, `backlot-asi`):**
  - Added `InputArbiter` (focus stack, stuck-key TTL, focus-loss clearing, 200 ms grace window), `NativeDatabindingMenuBackend`, live `MenuHost` value getters & re-registration preservation, and `backlot_menu_{get,set}_{toggle,slider,choice}` / `backlot_menu_drain_action` C-ABI exports.
  - Added `PromptMode` (`Press`, `Release`, `Hold`, `Mash`) + rich `InteractionPrompt` lifecycle syncing (`sync_ui_prompts_into`), automatic `menu_settings.json` persistence, and `58` Lua `host.*` APIs (adding `get_menu_toggle`, `get_menu_slider`, `get_menu_choice`, `register_native_prompt`, `remove_prompt`, `set_prompt_state`, `inject_game_event`) synced across `types/backlot.lua`, `docs/lua-api-reference.md`, and `docs/llms-full.txt`.

## [0.1.0-preview.5] - 2026-11-29

### Added
- **Animation Architecture (Phases 1–5):**
  - **Smooth Transitions (`inertialize.rs`, `pose_match.rs`):** Critically damped spring inertialization (`0.15 s` default half-life) with tracked linear/angular velocities for Euphoria handoff, compute-on-load 30 Hz `.bclip` pose-feature matching (`best_pose` / `match_phase`), and Stage 2 capture-zone root-motion warping.
  - **Multi-Chain Full-Body IK (`ik.rs`, `pose_eval.rs`):** 6-DoF socket/bone effectors (`PositionOnly`, `AlignNormal`, `Full6DoF`), iterative Spine/Clavicle/Neck/Head CCD + Two-Bone refinement, anatomical swing-twist joint limits, and role `yield_weight` distribution.
  - **Typed Sockets, Corridors & Local SDFs (`corridor.rs`, `local_sdf.rs`, `body_proxy.rs`, `backlot_export.py`):** `SocketKind` (`point`, `corridor`, `chain`, `surface_patch`), `ContactAnchorKind::CorridorAlign` sliding-axis rail solver + `CorridorContactTelemetry`, `.bsdf` v1 quantized 3D signed-distance grids + 1-click Blender `Bake Local SDF`, and bidirectional soft-tissue yielding.
  - **Reactive Drivers, Spring Bones & Phase Warping (`contact_driver.rs`, `spring_bones.rs`):** Declarative `[[contact_drivers]]`, framerate-independent second-order `[[spring_bones]]`, procedural breathing, and monotonic `PhaseWarpProfile` (`linear`, `snap_apex`, `heavy_impact`, `beat_synced`).
  - **Semantic Garment System & RAGE Contracts (`garment.rs`, `lease.rs`, `cr_skeleton.rs`):** `GarmentSlot` / `GarmentState` registry, `garment:*` sockets, `garment_thickness_mm` volume padding, `LeaseScope::Appearance`, `InjectClothColliders`, `SetEuphoriaVelocityHandoff`, `MockBridge` appearance snapshot/restore, `CrSkeletonPoseView`, and `RDR2_TESTBED_SIGNATURE_CHAINS`.
- **Guardrails Hardening & Ecosystem Tooling:**
  - Generic `RigProfile` non-biped FK/inertialization/pose matching, `SkeletonMetrics::from_live_world_bones`, scale-proportional pelvis motion, `FirstPersonStabilizer` (`±15° @ 4 Hz` attenuation + clamped free-look), deterministic 5-stage `evaluate_pose_layer_stack_into`, and `ContentRating` (`sfw` / `mature`) + `categories`.
  - **C-ABI v0.8 & Lua 5.4 (`51` `host.*` APIs, `19` hooks):** Added `OnGarmentStateChanged` (17), `OnApproachFailed` (18), `set_scene_phase_warp`, `get_contact_telemetry`, `set_spring_bone_scale`, `set_garment_state`, `get_garment_state`, `jump_to_node` match options, `I0616` conformance check, `< 5 ms` `logs/boot_selftest.json`, Remote DevTools IPC + `/api/live-*` Studio proxy routes, `CreatorOverlayState` (`backlot-menu`), `create_starter_rig.py`, Mixamo/BVH-to-`.bclip` converter, `docs/body-wardrobe-override-guide.md`, and 4 new executable Lua cookbook recipes (Recipes 7–10).

## [Unreleased] / `0.1.0-preview`

### Added
- **Stages 1–3 (Core Foundation):** Acyclic 12-crate Rust workspace (`backlot-scan`, `backlot-bridge`, `backlot-stage`, `backlot-cast`, `backlot-sdk`, `backlot-asi`, `backlot-cli`), `manifest.toml` parser/linter, N-actor `SceneRunner`, Two-Bone IK, posture BFS, `AlignmentNudgeStore`, 1Hz `ActorSim`, `GTASIM1` sidecars, Blender exporter (`tools/blender/backlot_export.py`), Live Studio (`127.0.0.1:7878`), and dual-OS CI.
- **Stage 4 (Overrides, Camera & `Rage9Bridge`):** `[[overrides]]` partial overrides, spring-arm cinematic camera, `Rage9Bridge<O: Rage9NativeOps>`, `AsiLifecycleController`, `CrashRingBuffer`, and loader-lock-safe Windows `DllMain`.
- **Stage 6–8 (SDK v0.3, Standalone `backlot-menu`, `.bclip`, Loader & Scan v2):** `backlot-menu` + `BacklotMenu.asi` (`include/backlot_menu.h`), `BCLP` v1 `.bclip` runtime pose injection, `backlot-loader` (`version.dll`/`dinput8.dll` proxy + single-player gate), PE/RTTI/xref scanner, x64 detour relocator, Day-1 dumpers, VEH crash handler, and `StudioIpcServer` (`127.0.0.1:7879`).
- **Stage 9A (Living-World Core & Release Packaging):** `WorldChronicle` (`BLCHR1`) district rumor propagation, `ActorStateFlags::MASKED`, flagship `showcase/living-world/` pack + plugin, and `backlot-cli package` FOMOD/modular release bundler.
- **Stage 10A (Framework API v0.4):** Pack-namespaced `.bclip` loading, `PackDirWatcher` hot-reload, `[scenes.trigger]` auto-registration, `SceneSpec.tags` + `allow_combat_or_downed`, `ManifestSnapshot::query_scenes`, `SceneRunner::jump_to_node`, cosave `plugin_data`, `OnCustomEvent` pub/sub, `OnWitnessAlert`, and `OnMenuAction`.
- **Stage 10B-1 (RAGE 9 Wearables/BOLO, Distributions & Anim Layers):** `WearableFlags`, `PoliceBoloSnapshot` recognition matching, `[[distributions]]` SPID-style entity tagging with provenance, `[[anim_layers]]` OAR-style nested boolean layers, and `ActorLayerEvalTrace`.
- **Stage 10B-2A (Living-World Guardrails & ABI v0.5):** `EntityLeaseRegistry` scoped TTL leases, `ConsequenceRegistry` prioritized/weighted handoffs, `ActorStateFlags::LETHAL_PENDING` + bidirectional pacification, 3-tier `ActorTier::{Ephemeral, Promoted, Vip}` + `GameClockTimer`, `VehicleSnapshot`, and `OnPreDeath`/`OnConsequenceResolve`/`OnHandoff`/`OnGameTimer` hooks.
- **Stage 10B-2B (AddressLib, Crossmap, VEH Hardening, Profiler, Hotkeys, `menu.toml` & Wrapper SDKs v0.6):** `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), `GameTargetProfile` (`gta6_default` + dev-only `rdr2_testbed`), lock-free VEH breadcrumb ring + crash blame attribution, `HookDispatcher` per-plugin latency profiler + `GetProfilerStats`, `HotkeyRegistry`, declarative `menu.toml` + atomic `menu_settings.json` persistence, `backlot-cli addresslib`/`profile`, and C++17 (`include/backlot_sdk.hpp`), Rust (`templates/sample-plugin-rust/src/backlot_wrapper.rs`), and C# (`include/BacklotSdk.cs`) wrappers.
- **Docs & Release Infrastructure:** `book.toml` (`mdBook`), `docs/llms.txt` AI agent index, `schemas/{plugin,menu}.schema.json`, `docs/PUBLISHING.md`, and `.github/workflows/{docs,release}.yml`.
