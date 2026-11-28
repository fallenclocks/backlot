# Backlot — Antigravity Session Handoff

**Project Root:** `./` (repository root)  
**Framework Name:** **Backlot** (`backlot-*` crates — never `rage-*`)  
**Target Game / Runtime:** Grand Theft Auto VI (RAGE 9) on **Windows PC (`x86_64`)**  
**Dev Environment:** **macOS (`arm64`)** with Homebrew Rust (`/opt/homebrew/bin`)  
**Current Verification State:** `85/85` workspace unit tests passing (`+ 9/9` `backlot-bridge --all-features`), `0` clippy warnings under `cargo clippy --workspace --all-targets --offline -- -D warnings` (post-[`docs/internal/CODE_REVIEW.md`](CODE_REVIEW.md) remediation at `70dda9a`).

> Always prepend `export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH";` when running `cargo` from shell automation on this Mac.

---

## 1. Repository Map

| Path | Responsibility | Status |
| :--- | :--- | :--- |
| `crates/backlot-bridge` | Engine-agnostic POD types, generational `EntityHandle`, 5 mm quantized `SkeletonMetrics` (incl. `torso_depth_mm`), entity-parented `AnchorSnapshot`, `WorldSnapshot` (incl. `loaded_anim_dicts`), `SpatialClearance`, dual-channel SPSC `CommandQueue` (`Lifecycle` lossless + `PerFrame` lossy, incl. `SetCinematicCamera` / `ClearCinematicCamera`), `GameBridge`, `MockBridge` (with deterministic Stage 1 nav, slope simulation & active camera tracking), `.trace.jsonl` recorder/differ. | Complete & tested (7 tests) |
| `crates/backlot-stage` | `manifest.toml` parser (`schema_version = 1`), `[[overrides]]` conditional partial pack overrides (`PartialOverrideSpec`), semantic/SemVer/IK/Blender/override linter, dependency-ordered multi-pack loader & polling `PackDirWatcher` (`pack_loader.rs`: `resolve_pack_load_order`, `load_packs_from_dir`), generational `ManifestSnapshot` (with `bone_masks` & priority-sorted `overrides`) + `AnimStreamLedger` refcount differ, synchronous N-actor `SceneRunner` (2-stage locomotion + auto-derived capture radius, pre-stream & slope clearance gate, despawn/combat/death abort + `StopLayeredClip` + `ClearCinematicCamera` teardown, live `keyframes` / `ik_pins` / `windows` / `OnWindow`+`OnInput`+`OnMeter` edges / additive `bone_masks`, spring-arm `SetCinematicCamera` preset tracking, posture-state BFS `find_posture_transition_path`, continuous `intensity` scaling), hardened 6-step analytic Two-Bone IK solver, persistent `AlignmentNudgeStore` (`nudge.rs`). | Complete & tested (14 tests) |
| `crates/backlot-cast` | Off-thread `1Hz` ambient NPC sim (`ActorSim` + lock-free `CastReadView`), SplitMix64 `PersonalityTraits`, sanitized `CustomMeterState`, timed `status_tags`, pairwise `RelationshipMemory`, bounded LRU `ProfileRegistry`, atomic checksummed JSON sidecars (`GTASIM1` v1), filtered/cooldown witness alerts & combat/downed/ragdoll/despawn emergency aborts. | Complete & tested (4 tests) |
| `crates/backlot-sdk` | Versioned C-ABI v0.2 (`include/plugin_sdk.h`), `libloading` cross-platform dynamic plugin loader (`loader.rs` — `.dylib` on macOS, `.dll` on Windows PC) with `catch_unwind` host trampolines & safe drop order, automatic fault-isolated `/plugins` directory loader (`plugin_dir.rs`: `discover_plugin_paths`, `load_plugins_from_dir`), bounded declarative `UiRegistry` (`ui.rs`: prompts, radial entries, HUD meters), `HookDispatcher` (priority chaining, re-entrancy guard, `catch_unwind` + panic circuit breaker), hardened vendored Lua 5.4 (`mlua 0.10` `StdLib::ALL_SAFE`, lossless 64-bit hashes, `host.*` UI registration with staged rollback) sandbox. | Complete & tested (8 tests) |
| `crates/backlot-scan` | Offline IDA wildcard `AobPattern` scanner (`scan_unique` refuses ambiguity with 2-hit early exit), `SignatureChain` fallbacks, checked `resolve_rel32`, validated PE32+ `TimeDateStamp`/`SizeOfImage` parser, `OffsetCache`. | Complete & tested (2 tests) |
| `crates/backlot-native` | `Rage9Bridge<O: Rage9NativeOps>` implementing `GameBridge` (script-fiber thread affinity guard, generational entity validation, pooled `OutfitPoolHandle` tracking, multi-probe slope/obstruction `check_spatial_clearance`, exhaustive command & camera dispatch), cross-platform `StubNativeOps`, Windows-gated `Win32Rage9Ops`, and `RAGE9_SIGNATURE_CHAINS` AoB table. | Complete & tested (5 tests) |
| `crates/backlot-asi` | `cdylib` composition root (`panic = "unwind"`, `MockBridge` excluded from non-test builds), `RuntimeHost<B: GameBridge>` with `guarded_tick` (incl. `set_crash_log_path` auto-flush on caught panic), `ui_registry: UiRegistry` + `load_plugins_from_dir` (`/plugins` wiring), `swap_packs` & `poll_pack_watcher` live hot-reload, `prepare_for_save_or_load` & `recover_after_load`, off-thread `1Hz` `CastWorker` over `triple_buffered_snapshot` + `command_queue_pair`, routed `SimProposal` emergency aborts & `HookDispatchContext` deferred actions, `AlignmentNudgeStore` + sidecar persistence, zero-alloc 256-entry atomic-flushed JSON `CrashRingBuffer`, lock-free `AsiLifecycleController`, loader-lock-safe Windows `DllMain` (`win32_entry.rs`), conservative Windows SP/anti-cheat gate. | Complete & tested (12 tests) |
| `crates/backlot-cli` | Dual-format (`--format human\|json`) CLI: `lint` (single manifest or multi-pack directory), `ik-probe`, `sim` (`--pack` or `--packs-dir`), `diff`, `inspect-save`, `abi-check`, `conformance` (supports `.dylib`/`.dll`/`.so`), `smoke-mock`, and multi-pack browser **Backlot Live Studio** (`studio` on `127.0.0.1:7878`). | Complete & tested (2 tests) |
| `schemas/manifest.schema.json` | JSON Schema Draft 2020-12 for `manifest.toml` (incl. `PostureState`, `approach`, `ik_pins`, `windows`, `keyframes`, `overrides` / `PartialOverrideSpec`). | Up to date |
| `templates/sample-anim-pack/manifest.toml` | 2 linted sample scenes (`cqc_wall_pin`, `cqc_punch_combo`) with posture tags and `[scenes.approach]` override example. | Up to date |
| `templates/sample-override-pack/manifest.toml` | Starter conditional override-only pack (`[[overrides]]`) targeting `acme.grappling-core:cqc_wall_pin` under low initiator stamina. | Up to date |
| `templates/sample-plugin-{rust,cpp,csharp,lua}` | Starter plugin templates targeting C-ABI v0.2 & Lua 5.4 (`sample-plugin-cpp/plugin.cpp`, `sample-plugin-rust`, and `sample-plugin-lua/plugin.lua` verified passing `backlot-cli conformance`). | Up to date |
| `tools/blender/backlot_export.py` | Dual-mode Blender 4.x/5.x add-on (`N-Panel -> Backlot` + `File -> Export` + Add-on Preferences + one-click **Preview in Backlot Studio**) & zero-dep Python CLI (`--demo-export --lint`). Extracts `win:` windows, animated `IKPIN_*` `backlot_weight` F-Curves (Blender 4.x & 5.x slotted Actions), and `SKEL_ROOT` root-motion velocity. Verified live in Blender 5.3.0 + `backlot-cli lint`/`sim`. | Up to date (v0.2.0) |
| [`README.md`](../../README.md) | Platform overview, 5 pillars, workspace table, and offline quickstart commands. | Up to date |
| [`docs/ROADMAP.md`](../ROADMAP.md) | Live stage tracker, locked architectural decisions, and checklists for Stages 6–9. | Up to date |
| [`docs/animator-guide.md`](../animator-guide.md) | Animator & pack creator guide: folder structure, SemVer deps/conflicts, Blender 4.x/5.x export, conditional `[[overrides]]`, CLI test loop, and `E0200`–`E0225` lint codes. | Up to date |
| [`docs/plugin-sdk-guide.md`](../plugin-sdk-guide.md) | Plugin SDK guide: C-ABI v0.2 (`include/plugin_sdk.h`), priority hook chains & panic circuit breaker, declarative `UiRegistry` API, Lua 5.4 sandbox, `/plugins` auto-loading, and `abi-check` / `conformance`. | Up to date |
| [`docs/internal/ARCHITECTURE_HANDOFF.md`](ARCHITECTURE_HANDOFF.md) | Deep architectural spec + Sections 7–8 (locked invariants & dual-audience debugging tools). | Reference |
| [`docs/BLENDER_RIG_SPEC.md`](../BLENDER_RIG_SPEC.md) | Canonical `rage9_biped_v1` rig hierarchy, coordinate contract (`z_up_rh`, `-Y`, `1.0 m`, `30 fps`), and Blender tagging conventions. | Up to date |

---

## 2. Locked-In Architectural Invariants

1. **Zero-Lag Main-Tick Split:** `backlot-stage` (scene state machine + Two-Bone IK) runs **synchronously** on the host simulation tick; `backlot-cast` (`1Hz`), sidecar I/O, and hot-reload parsing run off-thread via triple-buffered `WorldSnapshot`.
2. **Safety & FFI Boundaries:** Workspace enforces `unsafe_code = "deny"` (allowed only in `backlot-scan`, `backlot-native`, `backlot-sdk`, `backlot-asi`). `backlot-asi` compiles with `panic = "unwind"` so `catch_unwind` isolates panicking plugins.
3. **Zero Resource Leaks:** Every `start_scene` retains anim dicts in `AnimStreamLedger`, snapshots actor appearances, suppresses pairwise collisions, and locks AI. Every completion, abort, combat interrupt, or steep-slope rejection guarantees exact release/restore (`final_leaked_dicts == 0`, `final_unclosed_outfits == 0`).
4. **Two-Stage Locomotion & Dynamic Capture Radius:**
   * If `capture_radius_m` is omitted in `manifest.toml`, `compute_capture_radius_m` derives it dynamically from the initiator's `SkeletonMetrics` arm reach (`arm_span * 0.42`, scaled `0.78×` for close-contact/ground or `0.95×` for `Hit` strikes, clamped `[0.35, 1.10]`).
   * Stage 1 (`ScenePhase::Approaching`) emits `NavigateToAnchor`, waits until arrival **and** all pinned dicts appear in `WorldSnapshot.loaded_anim_dicts`, and aborts cleanly on steep slopes (`> max_slope_deg`, default `15°`) or timeout before entering Stage 2 (`Playing`).
5. **Two-Bone IK Invariants (Do Not Regress):**
   * Standing pelvis height uses `0.99 * (upper_leg + lower_leg)` so feet rest at heel height (`~25 mm`), never floating.
   * Pelvis drop clamps relative to actual hip-to-foot distance so knee flex never overshoots `max_knee_flex_deg` (even on 7'0" → 3'0").
   * Arm pole vector is anatomically posterior (`y = -0.15, z = shoulder - 0.35`) to prevent uppercut pole flips.
6. **Cross-Platform Discipline:** Keep macOS native dev/tests green at all times; gate Windows-only hooking/Win32 APIs behind `#[cfg(target_os = "windows")]`.

---

## 3. Essential Verification Commands

```bash
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

# 1. Full workspace tests + strict clippy
cargo test --workspace --offline && cargo clippy --workspace --all-targets --offline -- -D warnings

# 2. Multi-pack dependency lint & headless simulation
cargo run --offline -p backlot-cli -- lint templates --format json
cargo run --offline -p backlot-cli -- sim --packs-dir templates --ticks 120 --format json

# 3. Launch Backlot Live Studio (live manifest.toml hot-reload, walk-in, intensity, nudges, JSON log copy)
cargo run --offline -p backlot-cli -- studio --packs-dir templates

# 4. Verify Blender exporter -> backlot-cli lint pipeline
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo
cargo run --offline -p backlot-cli -- lint /tmp/backlot-blender-demo/manifest.toml --format json

# 5. Verify Lua, C++17, and Rust plugin conformance (macOS .dylib; same loader loads .dll on Windows)
cargo run --offline -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
cargo run --offline -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json
cargo build --offline --manifest-path templates/sample-plugin-rust/Cargo.toml
cargo run --offline -p backlot-cli -- conformance templates/sample-plugin-rust/target/debug/libsample_plugin_rust.dylib --format json
```

---

## 4. Recommended Next Milestones for Antigravity

> **Live Tracker:** See [`docs/ROADMAP.md`](../ROADMAP.md) for the authoritative, checkbox-tracked plan covering **Stages 6–9**.

1. ~~**Windows Cross-Compile & CI Pipeline:**~~ *(Completed in `.github/workflows/ci.yml` — runs `macos-latest` + `windows-latest` tests incl. `--all-features`, `-D warnings` clippy, release `backlot-asi` build + Windows `dumpbin` `DllMain` export check, sample & override pack `lint`, headless `sim`, plugin `conformance`, and Blender demo export lint.)*
2. **Launch-Day RAGE 9 Signatures & `Win32Rage9Ops` Wiring:** Populate `RAGE9_SIGNATURE_CHAINS` in `crates/backlot-native` with official GTA VI PC patterns validated by `SignatureChain::resolve`, replace `Win32Rage9Ops`'s `StubNativeOps` delegation with live script-fiber natives, and wire the official PC single-player detector in `backlot-asi::is_online_or_anticheat_active`.
3. ~~**Blender Exporter Phase 2:**~~ *(Completed & verified in Blender 5.3.0 — `IKPIN_*` F-Curve sampling, `win:` markers, `SKEL_ROOT` root-motion velocity, `File -> Export` hook, `backlot-cli` auto-discovery, and N-Panel Studio preview button.)*
4. ~~**Sprint 4B — Conditional Partial Overrides & Cinematic Camera:**~~ *(Completed — `[[overrides]]` / `PartialOverrideSpec` pack-level partial clip, facial, audio, and camera-hint overrides with priority & condition resolution in `backlot-stage`, plus collision-raycasted `SetCinematicCamera` / `ClearCinematicCamera` spring-arm commands in `backlot-bridge` and `SceneRunner`.)*
5. ~~**Sprint 4C — `Rage9Bridge` & Loader-Lock-Safe Windows Entry:**~~ *(Completed — `Rage9Bridge<O: Rage9NativeOps>` with script-fiber affinity guard, generational entity validation, pooled `OutfitPoolHandle` tracking, and multi-probe clearance checks in `backlot-native`, plus `AsiLifecycleController`, atomic `CrashRingBuffer` flush, and loader-lock-safe `DllMain` in `crates/backlot-asi/src/win32_entry.rs`.)*
6. ~~**Sprint 5A & 5B — Multi-Pack Dependency Resolver, Watcher Wiring & Save/Load Recovery:**~~ *(Completed — `backlot-stage::pack_loader` with SemVer/conflict topological pack sorting `resolve_pack_load_order`, `load_packs_from_dir`, and `PackDirWatcher`; multi-pack `backlot-cli lint <dir>`, `sim --packs-dir`, and `studio` aggregation + CI verification; `RuntimeHost::set_crash_log_path` panic auto-flush, `swap_packs`, `poll_pack_watcher`, `prepare_for_save_or_load`, and `recover_after_load` in `backlot-asi`.)*
7. ~~**Plugin SDK v0.2, `/plugins` Auto-Loader & Creator Docs:**~~ *(Completed — C-ABI v0.2 backward-compatible `UiRegistry` descriptors in `include/plugin_sdk.h` and `backlot-sdk::ui`, Lua `host.*` UI registration with staged rollback, fault-isolated `/plugins` directory loader in `backlot-sdk::plugin_dir` wired into `RuntimeHost::load_plugins_from_dir` + `RuntimeHost.ui_registry`, and creator documentation in `README.md`, `docs/animator-guide.md`, and `docs/plugin-sdk-guide.md`.)*
8. **Live Script-Fiber Integration & `hudhook` Studio Overlay:** Wire `RuntimeHost<Rage9Bridge<Win32Rage9Ops>>` onto the GTA VI PC script fiber alongside a `#[cfg(target_os = "windows")]` `hudhook` ImGui Creator Studio overlay and mid-scene save/load / ped-stream-out recovery hooks.
