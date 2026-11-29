# Changelog

All notable changes to Backlot are documented in this file.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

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
