# Backlot Roadmap & Stage Tracker

**Baseline Commit:** `6ee1010` + live RDR2 prompt/HUD/invoker hardening (see git log)  
**Verification Baseline:** `309/309` workspace unit tests passing, `0` clippy warnings (`-D warnings`).  
**Status Legend:** `[x]` Done · `[-]` In Progress · `[ ]` Planned  

> **Maintenance Rule:** Update the checkboxes and baseline commit above as each stage or sprint completes so any new session can resume immediately with full context.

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
- [x] **Hardening Pass — Code Review Remediation (`70dda9a`):** All `C1–C5`, `H1–H11`, `M1–M12`, and `L1–L2` findings resolved and documented in [`docs/internal/CODE_REVIEW.md`](internal/CODE_REVIEW.md) (`85/85` workspace tests + `9/9` `backlot-bridge --all-features`, `0` clippy warnings).

---

## Stage 6: SDK v0.3, Standalone `backlot-menu`, Pack Ergonomics & Repo Modularity

- [x] Extract zero-dependency `crates/backlot-plugin-abi` and update `templates/sample-plugin-rust` to depend only on `backlot-plugin-abi`.
- [x] Build standalone `crates/backlot-menu` (depends only on `serde`) + `include/backlot_menu.h` + `MenuFrontendBackend` trait (Day-1 pause drawer + future native GTA VI Pause Menu tab backend), Pause Menu settings tree, radial wheel, L2 interaction prompts, and first-boot welcome guide.
- [x] Build optional standalone `crates/backlot-menu-asi` (`BacklotMenu.asi`) and feature-gate `backlot-asi` (`menu` feature + runtime detection of an already-loaded `BacklotMenu.asi`).
- [x] Upgrade Plugin SDK to C-ABI v0.3: native `register_hook`, `plugin_shutdown`, multi-actor `queue_trigger_scene`, live cast/world/UI query APIs, `OnPromptSelected` / `OnRadialSelected` callbacks, Lua parity (`host.import`, `host.get_config`), `SamplePlugin.csproj`, and `templates/sample-menu-mod/`.
- [x] Pack & storage ergonomics: canonical split path resolver (`<GTA6_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`), `[scenes.trigger]` & `[assets]` in `manifest.toml` + `schemas/manifest.schema.json`, pack-namespaced `bone_masks`, `plugin.toml` manifests, per-pack quarantine in `pack_loader.rs`, and non-destructive `user/overrides.toml`.
- [x] Reorganize internal engineering notes into `docs/internal/` (`ANTIGRAVITY_HANDOFF.md`, `ARCHITECTURE_HANDOFF.md`, `CODE_REVIEW.md`) and update `README.md` + Player/Creator/mod-archive packaging guides.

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
- [x] Ergonomic C++17 (`include/backlot_sdk.hpp`), Rust (`templates/sample-plugin-rust/src/backlot_wrapper.rs`), and C# (`include/BacklotSdk.cs`) wrapper SDKs + updated starter templates.

---

## Stage 10C: Post-Preview Modder DX Enhancements (In Progress)

- [x] **Tiered Plugin Tick Rates & C-ABI `v0.7` (`d290c0fd`):** `HookKind::OnTickSim = 15` (hitch-clamped 20 Hz fixed-step, 10k Lua budget) & `HookKind::OnFrame = 16` (60+ Hz, capability-gated `capabilities = ["on_frame"]` for Lua, 3k budget), `ev.delta_sec`/`ev.delta_ms`/`host.get_delta_sec()`, zero-cost idle skipping (`has_active_listeners`), `Arc<HookQueryState>` sharing, per-tier profiler entries, and `I0615`/`E0615` conformance checks.
- [x] **Regional Body-Volume Retargeting, Contact Profiles, 3D Audit CLI, 3D Live Studio & 1-Click Blender UX (`72b4f68d`):** Asymmetric regional `SkeletonMetrics`, zero-offset surface IK pins, 2-iteration forearm/shin capsule push-out, `[contact_profiles]` / `[scenes.nodes.contact_anchor]` / `[[scenes.nodes.contact_rules]]` (`E0228`), rotation-only 256-track `.bclip` + `BoneMaskSpec` enforcement, `backlot-cli audit` (`E1001`–`E1007`, 4-panel SVG contact sheets), expanded `ik-probe`, overhauled offline 3D Live Studio, and 3-box 1-click Blender N-Panel.
- [x] **Named Mesh Sockets, Generic `bone_to_bone` Contact Anchors & Arbitrary Bone Lookup (`7f31c16`):** Cross-pack overridable `[sockets.<name>]` (including socket-only body-override packs, `E0203`), generic `kind = "bone_to_bone"` contact anchors honoring `allow_overlap` vs. `surface_contact`, unified `resolve_bone_id` for `FACIAL_*`/finger/custom bones (`E0229`), and 1-click Blender `Add Mesh Socket`, `Set Contact Anchor`, and `backlot_auto_contact_anchor`.
- [x] **Dual Human + AI Documentation Foundation:** Per-function Lua 5.4 API reference & 6-recipe Genre Cookbook (`docs/lua-api-reference.md`), LuaLS type stubs (`types/backlot.lua`), single-file AI context bundle (`docs/llms-full.txt`), and automated zero-drift API parity + executable cookbook tests.
- [x] **Animation Architecture Phases 1–5 & Guardrails Hardening (`211094d`):** Critically damped spring inertialization (`inertialize.rs`), 30 Hz `.bclip` pose-feature matching (`pose_match.rs`), Multi-Chain Full-Body IK + 6-DoF effectors + swing-twist limits (`ik.rs`), typed `SocketKind` + sliding-axis `CorridorAlign` (`corridor.rs`) + `.bsdf` quantized local SDF grids (`local_sdf.rs`) + Blender 1-click **Bake Local SDF**, `[[contact_drivers]]` (`contact_driver.rs`), `[[spring_bones]]` (`spring_bones.rs`), non-linear `PhaseWarpProfile`, semantic `[garment_states.*]` + `LeaseScope::Appearance` (`garment.rs`), generic non-biped `RigProfile` (`rig_profile.rs`), `FirstPersonStabilizer` (`first_person.rs`), `SkeletonMetrics::from_live_world_bones`, deterministic 5-stage `evaluate_pose_layer_stack_into`, `ContentRating`, `CrSkeletonPoseView` + `RDR2_TESTBED_SIGNATURE_CHAINS` (`cr_skeleton.rs`), `create_starter_rig.py` + BVH/Mixamo-to-`.bclip` converter, `CreatorOverlayState` (`backlot-menu`), and **C-ABI `v0.8`** (`51` Lua `host.*` APIs, `19` hooks, `I0616` conformance).
- [x] **Auto-Boot Startup Self-Test (`logs/boot_selftest.json`) & Remote DevTools IPC:** Fast automatic boot check on init (< 5 ms → `%LOCALAPPDATA%\Backlot\logs\boot_selftest.json`, verifying inertializer, multi-chain IK, corridor solver, `.bsdf` 4,136-byte round-trip, spring bones, and garment registry), `GetLiveTelemetry` / `JumpToNode` / `HotReloadPacks` / `SetGarmentState` / `GetBootSelfTest` Studio IPC ops, `HookKind::OnApproachFailed = 18`, and 4 CI-tested genre Lua cookbooks + [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md) — see [`docs/sdk-primitives-roadmap.md`](sdk-primitives-roadmap.md).
- [x] **SDK Primitives Sprint A (Orthogonal Core Foundations, Lua Ergonomics & Single-Source ABI/Docs Codegen):**
  - Four orthogonal foundations: Unified **`StateBag`** (`state_get`/`state_set`/`on_state_changed` across `world|plugin|actor|vehicle|scene`), Unified **Keyed Channel Arbiter** (`acquire_channel`/`release_channel` integrated with `EntityLeaseRegistry` for `control_lock`, `hud_hidden`, `fast_travel`, `time_scale`, `combat_ignored`, `ambient_suspend`, `ai_flags`, `agency_flags`, `forbid_scene`, `transform_pin`), **Dotted GameplayTag Trie** (`Status.*`, `Anchor.*`, `Event.*`, `Region.*`, `BodyZone.*`), and **Single-Truth `GarmentState`** (deriving `WearableFlags`/BOLO/zone exposure).
  - Pull-query refactor (keep `HookQueryState` hot-scalars-only) + RAGE 9 thin reads (`get_actor_identity`, extended posture/activity flags, `get_time_of_day`, `get_player_companions`, `list_tracked_actors`, `ActorProfile.base_signature`, `get/adjust_relationship`, `get/record_rumor`, `on_region_changed` + `Region.*`), composable `stat_modifiers` & `[effects.*]`, `advance_game_clock` + `on_time_skip`, structured `emit_event` + sync `export`/`call_export`, `is_plugin_loaded`/`is_pack_loaded`, manual `resolve_consequences`, `settings.set`/`settings.save`, presets/i18n/`host.log`/per-mod file I/O.
  - ABI & DX hygiene: Fix `v0.8` ABI signatures, adopt `v0.9` `query_interface` + `HookPayloadView` + single-source `schemas/sdk_api.json` codegen (ABI + headers + Lua stubs + docs); Lua cooperative task scheduler (`backlot.spawn`), O(N) string helpers, `host.try_call`, filtered hooks, live Lua plugin hot-reload, circuit-breaker toasts, in-game dev console + Lua REPL + `ask_text`, split-manifest `include = [...]` for Blender safety, `backlot-cli new`, and `backlot-cli test <plugin_dir>` (`MockWorld` TDD runner) — see [`docs/sdk-primitives-roadmap.md`](sdk-primitives-roadmap.md).
- [x] **SDK Primitives Sprint B (Modern Scene Director, Multi-Slot Furniture, Wardrobe & Controller-First UI):**
  - Cross-pack reverse edges (`origin` + `soft = true`), generic `[[patches]]`, shortest-path `navigate_to_node`, 3-role `[actions.*]` (`actor`/`target`/`performer` + extensible `meta`), `[[sequences]]`, `auto_transitions` + `stall_scene_transition`, Observer vs. bounded Interception hook split (`on_scene_preparing`/`on_scene_node_entering`), `replace_scene_actor` / `transition_to_scene` / `relocate_scene` / `spectator_takeover` / `queue_trigger_scene(..., opts)`, role auto-sorting, and multi-slot dotted-tag `[[anchor_models]]`.
  - Wardrobe, economy & safe Tier-0/1 world hooks: `get_garment_info` + strip policies + `is_body_zone_exposed` + `on_outfit_changed`/`on_item_equipped`, decals (read/stack/TTL/swim-clean) + RAGE wetness/sweat/dirt scalars, actor weapon/cash transfer & stash containers, 4-layer channel-masked facial mixer + mouth arbitration, `set_actor_follow`, safe first-tick `on_entity_streamed_in`, `on_combat_state_changed`/`on_actor_weapon_changed`/`on_fall_landed`/`on_ragdoll_changed`, `Zone` triggers, `emit_sound_stimulus`, `report_crime`/`trigger_arrest`.
  - Controller-first UI: human key names + gamepad chords (`"LB+DPadDown"`) in `HotkeyRegistry`/`menu.toml`, D-pad/face-button navigation + RAGE glyphs for `DrawerMenuBackend`, cancellable `show_choice_modal`, `start_qte` + non-blocking tactical HUD, `MAX_MENU_ITEMS` (`256 -> 4096`) + dynamic `on_menu_open`/`update_menu_item`/`repeat = "role"`, and `dx`/`dyaw` sliders in `CreatorOverlayState`.
- [x] **SDK Primitives Sprint C (Physics / Corridor v2, Ambient Springs & C-ABI `v0.9` Native Pose/Debug):**
  - Scale-safe `BonePoseOverride.local_scale` (leaf/deform bones + scale-stripped child propagation in `solve_fk_world_bones_with_scales`) + footwear `heel_offset_mm` (`GarmentRegistry::effective_heel_offset_mm` & `SkeletonMetrics::with_heel_offset_mm`), Corridor v2 multi-waypoint splines (`waypoints_local`) + `auto_bind_compatible_sockets` + `host.get_active_contacts`, role-scoped `[[contact_drivers]]` + `ScaleX/Y/Z` + `SpringImpulseX/Y/Z` impulses, CBPC-style `SpringBoneSpec` extensions (`scope`, `condition`, `linear_gain`/`rot_gain`, spherical `colliders`) + opt-in LOD-gated `AmbientSpringRunner` (custom/non-RAGE bones by default, auto-skips `DEAD`/`RAGDOLL`/`CUTSCENE`).
  - C-ABI `v0.9` `GtaPhysicsApiV1` (`IFACE_PHYSICS_V1`: read-only live world bone transforms + lease-gated `apply_bone_pose_overrides`), `GtaDebugDrawApiV1` (`IFACE_DEBUG_DRAW_V1`: 3D wireframe/sphere/line gizmos + `host.draw_debug_line`/`host.draw_debug_sphere`/`host.get_world_bone_transform`), `localhost_ipc` `GetActiveContacts` telemetry (AI-NPCs & external haptics), plus owner-first `OnPromptSelected`/`OnRadialSelected` routing & `host.set_prompt_visible`.
- [x] **SDK Primitives Sprint D (Live Field DX, Focus Prompt Polish, F9 Inspector & Paired Alignment — From Live RDR2 Testing):**
  - **Paired Alignment & Collision Fix (`script_fiber.rs` + `backlot-asi`):** Wired `SET_ENTITY_NO_COLLISION_ENTITY` + `FREEZE_ENTITY_POSITION` + `SET_BLOCKING_OF_NON_TEMPORARY_EVENTS` + rotated `(offset_x, offset_y, offset_z, heading_offset_deg)` placement (`compute_paired_actor_b_pose`) in `fallback_paired_clips` (`play_paired_anim`), clean unfreeze & collision restoration on `ClearActorTasks`, and live `NativeFiberCommand::UpdatePairedNudge` driven by interactive `(X/Y/Z/Yaw)` sliders + Reset in the F9 Inspector tab.
  - **In-Game F9 Mod Manager & Live Inspector (`overlay.rs`):** Added scrollable mod settings panes (`MOD_VISIBLE_ROWS = 7`) + `WM_MOUSEWHEEL` scrolling + drag-to-move header bar + amber `[!]` keybind conflict badges (`keybind_has_conflict`) + clickable prompt `[Key]` pills for direct rebinding without triggering + `OverlayItemKind::ActionValue` live readouts; added the built-in **Inspector & Logs** sidebar tab showing focused NPC handle/`model_hash`/coords/distance, player cash, Honor, time of day, active prompts, queued fiber commands, live paired alignment sliders, and a scrollable color-coded plugin log/Lua error feed.
  - **Focus Prompt Pagination & Unbound Keycap Hygiene (`script_fiber.rs` + `backlot-asi`):** Added automatic `More... (p/N)` focus-prompt pagination (`paginate_prompts`, `MAX_VISIBLE_MOD_PROMPTS = 3`) so >3 mod prompts never get hidden behind RDR2's ~5-row cap alongside native Greet/Antagonize, wired `HookKind::OnL2Prompt` on focused NPC changes + `UiRegistry::visible_prompts()` syncing, and switched `<`/`>` hints to prefer visible bound control slots with `[<]`/`[>]` suffixes while polling direct VK keys.
  - **Tier 0B Native Polish & Automatic Cosave Flush:** Added fail-safe Honor frontend audio chime (`PLAY_SOUND_FRONTEND`), tracked per-actor `stripped_actors` so `restore_outfit` never resets untouched custom-dressed peds to preset 0, implemented outerwear `open`/`displaced` garment states and `NativeFiberCommand::SetActorPacified`, and wired automatic debounced + shutdown/reload `GTASIM1` session cosave persistence (`saves/session_autosave.gtasim`) with auto-load on boot.
- [-] **Day-1 RE & Tier 0→2 Accelerator Kit (Rehearsed live on `rdr2_testbed`):**
  - [x] Proxy loader process filtering (`PlayRDR2.exe` / launcher exclusion in `backlot-loader` & `backlot-asi`), resilient `StudioIpcServer` auto-rebind across Winsock resets, `backlot-cli doctor` self-test parsing, and 1-command `tools/dev/deploy-windows.ps1`.
  - [x] Read-only live PE/RTTI/anchor/image dumpers (`DumpKind::{ModuleProbe, PeImage}`), `backlot-cli auto-sig <pe_dump> <rva>`, `backlot-cli scan-pattern --rip-target`, and `backlot-cli dump-anchors` (verified live on decrypted retail `RDR2.exe`).
  - [x] Game-agnostic RAGE `scrNativeRegistrationTable` structural scanner & cycle-safe walker (`Plain` / `XorSelfAddress` / `SplitXor32`) — automatically discovered all `7,132` live `RDR2.exe` native handlers with zero hardcoded offsets — plus fiber-enforced `LiveNativeInvoker` & `LiveWorldProbeSnapshot` (`backlot-native`).
  - [x] Universal zero-lag 2-column MCM Mod Manager & Rockstar-style bottom-right keycap HUD (`F9` Mod Manager with mouse capture, 120 Hz optimistic slider dragging, clickable prompt triggering via `HookKind::OnPromptSelected`, and `menu_settings.json` persistence; `F10` HUD toggle; works over Vulkan & DX12 with zero API hooks).
  - [ ] Upgrade `backlot-native/src/detour.rs` with a full x64 instruction decoder (`iced-x86` or `MinHook`/`safetyhook` backend) so retail LTCG/AVX function prologues relocate safely.
  - [ ] Add a live before/after struct-diff memory probe in `backlot-asi` (SEH-guarded `try_read_mem` + Studio IPC) for rapid `CPed` / `CWanted` / `Wearables` offset discovery, and validate the full inject → dump → invoke → bone-override loop live on `rdr2_testbed` (RAGE 8).

---

## Stage 11: GTA VI PC Launch — Live Leonida Wiring, Optional Modules & Player Safety (Blocked on Game Release)

- [ ] **Tier 0 (Day-1 Native Floor):** Populate core `RAGE9_SIGNATURE_CHAINS` (`scrNativeRegistrationTable`, script fiber tick, pools), dump native table, and wire `Win32Rage9Ops` (with hosted `scrThread` `run_as` context) so living-world & Lua gameplay plugins run immediately.
- [ ] **Tier 1 (Skeleton Pose Hook):** Hook post-animation / pre-render `crSkeleton` pose write, verify live `crSkeletonData` against `rage9_biped_v1` via Stage 8 dumpers, and activate Day-1 `.bclip` Blender playback + Two-Bone IK without `.rpf`/`.ycd` tools.
- [ ] **Tier 2 & Optional Heavy Modules (`BacklotCombat`, `BacklotAudio`, `BacklotVisuals`):** Capability-gated C++ detours (`BacklotCombat`: `on_actor_damaged` with hit context, `on_melee_impact`, `on_item_consumed` veto, `CEvent*` `on_shocking_event`, `PoliceBoloSnapshot` deep hooks), build-locked `host.invoke_native` (`scrThread` `run_as` + PE build-stamp check), `BacklotAudio` (handle-based spatial `.wav`/`.ogg` + Voice Packs), and DX12 `BacklotVisuals` (2K UV normal-mapped fluid/drip shaders).
- [ ] **Player Safety, Modpack & Store Suite:** In-game **Backlot Manager** tab (quarantined packs, hotkey conflicts, `ContentRating` SFW/Mature filter, interactive `override_priority_deltas`), raise `MAX_PLUGIN_COSAVE_PLUGINS` (> 64) + automatic orphan cosave/world cleanup on mod uninstall, layered `modpack_overrides.toml` < `user/overrides.toml`, `backlot-cli doctor --bundle`, and signed `store/mods.toml` + `backlot-cli install <id>`.
- [ ] Verify RAGE 9 bridge invariants against retail PC build: 16-byte `ScriptHandle` layout, 64-bit model / 32-bit weapon hashes, active script VM context (`run_as`) for script-owned resources, and shared outfit pool release.
- [ ] Map official Leonida district hashes, audio cues, prop hashes, and tune rumor propagation / schedule coexistence against Rockstar's ambient NPC routines.
- [ ] Wire `NativePauseMenuStubBackend` once GTA VI's native frontend/Scaleform pause tab is reverse-engineered (`DrawerMenuBackend` covers Day 1).
- [ ] Cut final signed Windows release archives (`Backlot-AllInOne-FOMOD` + standalone optional files) and publish.
