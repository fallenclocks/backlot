# Backlot Roadmap & Stage Tracker

**Baseline Commit:** `70dda9a` (`Address code review findings (C1-C5, H1-H11, M1-M12, L1-L2) and add docs/CODE_REVIEW.md`)  
**Verification Baseline:** `85/85` workspace unit tests + `9/9` `backlot-bridge --all-features` tests passing, `0` clippy warnings (`-D warnings`).  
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

---

## Completed Foundations (Stages 1–5 & Hardening)

- [x] **Stages 1–3 — Core Foundation:** Acyclic crate DAG (`backlot-scan`, `backlot-bridge`, `backlot-stage`, `backlot-cast`, `backlot-sdk`, `backlot-asi`, `backlot-cli`), `manifest.toml` parser/linter, N-actor `SceneRunner` + Two-Bone IK + posture BFS + `AlignmentNudgeStore`, `1Hz` `ActorSim` + `GTASIM1` checksummed sidecars, C-ABI v0.1 + Lua 5.4 sandbox, Blender 4.x/5.x add-on (`tools/blender/backlot_export.py`), Backlot Live Studio (`127.0.0.1:7878`), and dual-OS CI (`macos-latest` + `windows-latest`).
- [x] **Stage 4 (Sprints 4B & 4C) — Conditional Overrides, Camera & `Rage9Bridge`:** Conditional partial overrides (`[[overrides]]` / `PartialOverrideSpec`), spring-arm `SetCinematicCamera` / `ClearCinematicCamera`, `Rage9Bridge<O: Rage9NativeOps>` + `StubNativeOps` + `Win32Rage9Ops`, `AsiLifecycleController`, atomic `CrashRingBuffer` flush, and loader-lock-safe Windows `DllMain`.
- [x] **Stage 5 (Sprints 5A, 5B & 5C) — Multi-Pack Loader, Save/Load Recovery & UI SDK v0.2:** Dependency-ordered multi-pack loader & `PackDirWatcher` (`E0220`–`E0225`), `RuntimeHost<Rage9Bridge>` hot-reload & save/load recovery, C-ABI v0.2 declarative `UiRegistry` + Lua `host.*` UI bindings + fault-isolated `/plugins` loader, adoption-focused `README.md`, `docs/animator-guide.md`, and `docs/plugin-sdk-guide.md`.
- [x] **Hardening Pass — Code Review Remediation (`70dda9a`):** All `C1–C5`, `H1–H11`, `M1–M12`, and `L1–L2` findings resolved and documented in [`docs/CODE_REVIEW.md`](CODE_REVIEW.md) (`85/85` workspace tests + `9/9` `backlot-bridge --all-features`, `0` clippy warnings).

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

## Stage 9B: GTA VI PC Launch — Live Leonida Wiring & In-Game Polish (Blocked on Game Release)

- [ ] Populate `RAGE9_SIGNATURE_CHAINS` in `backlot-native`, wire `Win32Rage9Ops` script-fiber natives, and verify live `crSkeletonData` against `rage9_biped_v1` using Stage 8 dumpers.
- [ ] Map official Leonida district hashes, audio cues, prop hashes, and tune rumor propagation / schedule coexistence against Rockstar's ambient NPC routines.
- [ ] Wire `NativePauseMenuStubBackend` once GTA VI's native frontend/Scaleform pause tab is reverse-engineered (`DrawerMenuBackend` covers Day 1).
- [ ] Cut final signed Windows release archives (`Backlot-AllInOne-FOMOD` + standalone optional files) and publish.
