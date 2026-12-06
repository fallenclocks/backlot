# Changelog

All notable changes to Backlot are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

Covers `a7e2447..ad9c3a1` plus the documentation status pass. **Nothing in this section has been verified in the running game** unless an entry says otherwise; "offline" means unit and integration tests against mocks or the test process. Status labels are defined in [`docs/ROADMAP.md`](docs/ROADMAP.md#status-labels).

### Added
- **Three-State Fail-Closed Safety Gate & Staged Arming (`backlot-bridge`, `backlot-native`, `backlot-runtime`, `backlot-asi`):**
  - Added `SessionProbe` (`Unknown` / `SinglePlayer` / `Online`) and a lock-free `SafetyGate` (`Unknown` -> `Confirmed` -> latched `Tripped`). `Win32Rage9Ops` answers `SinglePlayer` only when all three session natives answer "not online"; "cannot tell" is never safe.
  - Only the script-fiber foothold is installed before proof. The crash handler, graphics hooks and skeleton detours install after `30` consecutive clean probes. On a trip the runtime drops scenes in memory and discards queued commands without issuing a native; `single_player_safe` now reports the gate.
  - *Not verified in game.*
- **Skeleton Hook in ScriptHookRDR2 Mode (`backlot-asi`):** The `crSkeleton` pose hook, previously armed only on the DirectRage path, is now discovered on the script fiber and installed after the gate confirms through a one-shot `DeferredHookSlot`. *Not verified in game.*
- **Live Capability Table & Op Outcomes (`backlot-bridge`, `backlot-native`, `backlot-runtime`):** `BridgeCapabilities.live` reports seven named capabilities (`game_commands`, `skeleton_pose`, `garment_category`, `garment_state`, `custom_body_draw`, `world_probe`, `native_prompt`), computed by `Win32Rage9Ops` from its own state on every call. Skeleton pose and garment ops return `OpOutcome { Applied, Unsupported, Failed }`, and the runtime logs each distinct unsupported op once per session. *Not verified in game.*
- **C-ABI `v0.11` (`backlot-plugin-abi`, `backlot-sdk`, `include/`):** Added `SdkStatus::Unsupported = 9` (`GTA_SDK_UNSUPPORTED`) and `HostApiVTable::query_capability` (`36` vtable functions). `set_garment_state` and `play_clip` return `Unsupported` and stage nothing when the live backend lacks the capability. Additive only: a layout test pins all `35` `v0.10` offsets. Offline tests only.
- **Lua `host.supports` (`93` `host.*` APIs):** `host.supports(name)` returns the same live capability answer; `host.set_garment_state` and `host.play_clip` return `false` when the capability is missing. Offline tests only.
- **`backlot-cli live cycle`:** Unattended build -> deploy -> launch -> wait for `single_player_safe` -> `live smoke` + `live screenshot` -> quit loop with a JSON report per cycle. The launch command is never guessed and online flags are refused. The IPC protocol has no quit request, so quitting is a forced termination of the tracked process tree. *Exercised only against fakes and a stand-in process; not yet run against a real game session.*
- **Offline Guards (tests only):**
  - Extern-entry lint: every `extern "system"` / `extern "C"` definition in `backlot-native`, `backlot-asi` and `backlot-runtime` must be gated or panic-contained, or be allowlisted with a reason (`veh_handler` is allowlisted: it allocates and has no panic boundary).
  - `workspace_layers` pins the crate dependency tiers `T0`–`T5` and the rule that `backlot-native` and `backlot-stage` never depend on each other.
  - `schema_parity` pins `manifest`, `body_profile`, `plugin` and `menu` schemas to the serde structs and validates every sample under `templates/` and `showcase/`.
  - Stage/native soft-stretch IK reach parity sweep in `backlot-runtime`.
- **Status Labels & Known Gaps (docs):** `docs/ROADMAP.md` now defines **offline-only**, **wired-but-unverified** and **live-verified**, labels every stage and epic row from the code, and lists confirmed gaps. Seven hooks missing from `docs/lua-api-reference.md` are documented (§6C).

### Changed
- **Canonical Garment Slots (`backlot-bridge`, `backlot-stage`, `backlot-native`):** `GarmentSlotId` is the single slot definition. Before, the stage and the RDR2 backend numbered slots differently, so `top` acted on pants and `bottom` on gloves. `under_top`, `under_bottom` and `accessory` map to no RDR2 category and are reported as failed instead of touching every component. Plugin-facing numbering is unchanged. *Not verified in game.*
- **`hide_vanilla` Follows What Is Drawn (`backlot-runtime`):** A vanilla actor is hidden only while its custom body is in the published packet and the renderer reports completed draws, and is shown again after an 8-tick grace when drawing stops. *Not verified in game.*
- **Per-Actor Ground Normal (`backlot-native`):** The player, the focused ped and posed actors get one downward shape-test ray (at most `6` per snapshot) instead of a constant `[0, 0, 1]`. *Not verified in game: probe cost and returned normals are unmeasured.*
- **Septum Minimums Single-Sourced (`tools/blender/backlot_body_kit.py`):** `SEPTUM_MIN_REST_MM = 20.0` and `SEPTUM_MIN_DILATED_MM = 10.0` replace four differing values. They are authored constants with no recorded derivation, and a body whose septum cannot be measured now fails the build.
- **Documentation Honesty Pass:** "Shipped" and "Complete" claims in `README.md`, `AGENTS.md`, `docs/ARCHITECTURE.md` and `docs/ROADMAP.md` were replaced with the three status labels; `crates/README.md` now lists all 15 crates with roles and tiers; `README.md` and `docs/llms.txt` list all `31` CLI subcommands.
- **CLI Version Strings:** `backlot-cli abi-check --help` and the `new cpp-plugin` / `new rust-plugin` scaffolds said C-ABI `v0.9`; they now say `v0.11`. The `I0617` / `E0617` conformance message names its checks as the feature set added in `v0.9` instead of implying `v0.9` is current.

### Fixed
- **Crash When Another Overlay Already Hooks `Present` (`backlot-native`):** Because graphics hooks now install after the safety gate confirms, an overlay such as Discord has usually hooked `IDXGISwapChain::Present` first with a 5-byte jump. The 14-byte detour overwrote the bytes that hook returns to and the game exited with `0xC0000096` on the next frame. `build_chainable_detour` now replaces only the earlier jump and calls the earlier hook as the original; an entry path shorter than the patch is refused. *Seen and fixed in a live Story Mode session (DirectRage, DX12, build `1491.50`): gate confirmed, graphics and skeleton hooks armed, `live smoke` 5/5 and `live screenshot` passed.*
- **`live smoke` Default Dictionary (`backlot-cli`):** The default animation dictionary never streams in on RDR2, so `anim_stream_play_stop` always failed. The default is now a dictionary that loaded in the same live session.
- **Thread-Suspended Code Patching (`backlot-native`):** Patch writes suspend the process's other threads, refuse to write while a thread is inside the bytes being replaced (up to `8` attempts), and are serialised. Known limits: a thread created after the snapshot is not suspended, and a thread inside a function called from the stolen bytes is not detected. *Tested in the test process; not exercised in a running game.*
- **Hook Entries Never Run With an Empty Trampoline Slot (`backlot-native`):** A slot is never cleared once its jump has been live, uninstall restores bytes then waits for in-flight calls, and a refused restore keeps the hook recorded. *Not exercised in a running game.*
- **Snapshot Ring Ordering (`backlot-native`):** `publish_with` now stores the active slot before releasing the writer bit; a reader could previously see ticks go backwards (the stress test failed 7 of 40 runs before, 0 of 60 after).
- **Schemas (`schemas/`):** `manifest`, `body_profile` and `plugin` schemas declare every field the serde structs write; real packs under `showcase/` previously failed validation.
- **CI:** Repaired four broken rustdoc links and the stale ABI text guard.

### Previously Unrecorded C-ABI Versions
This file stops at C-ABI `v0.8`. Two later versions landed before this range without an entry; they are recorded here from the headers and [`docs/plugin-sdk-guide.md`](docs/plugin-sdk-guide.md). Neither is verified in game.
- **C-ABI `v0.9`:** Host-mediated sync RPC (`export_rpc`, `call_export`, `has_export`), direct clips (`play_clip`, `stop_clip`, `is_playing_clip`), `get_event_payload_hash`, mutable hook verdicts, and hooks `19`–`24` (`OnActorDamaged`, `OnMeleeImpact`, `OnWeaponFired`, `OnEntityCreated`, `OnEntityRemoved`, `OnShockingEvent`).
- **C-ABI `v0.10`:** Direct Touch and XPBD tethers (`direct_touch_grab`, `direct_touch_release`, `direct_touch_impulse`, `upsert_xpbd_tether`, `remove_xpbd_tether`; `35` vtable functions) and hooks `25` `OnPhysicalImpact` and `26` `OnWorldEvent`. The two hooks are registrable but the runtime never dispatches them, and the five calls return `Ok` without a capability check.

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
