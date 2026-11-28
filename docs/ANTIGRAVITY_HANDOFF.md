# Backlot — Antigravity Session Handoff

**Project Root:** `./` (repository root)  
**Framework Name:** **Backlot** (`backlot-*` crates — never `rage-*`)  
**Target Game / Runtime:** Grand Theft Auto VI (RAGE 9) on **Windows PC (`x86_64`)**  
**Dev Environment:** **macOS (`arm64`)** with Homebrew Rust (`/opt/homebrew/bin`)  
**Current Verification State:** `29/29` workspace unit tests passing, `0` clippy warnings under `cargo clippy --workspace --all-targets -- -D warnings`.

> Always prepend `export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH";` when running `cargo` from shell automation on this Mac.

---

## 1. Repository Map

| Path | Responsibility | Status |
| :--- | :--- | :--- |
| `crates/backlot-bridge` | Engine-agnostic POD types, generational `EntityHandle`, 5 mm quantized `SkeletonMetrics` (incl. `torso_depth_mm`), entity-parented `AnchorSnapshot`, `WorldSnapshot` (incl. `loaded_anim_dicts`), `SpatialClearance`, dual-channel SPSC `CommandQueue` (`Lifecycle` lossless + `PerFrame` lossy), `GameBridge`, `MockBridge` (with deterministic Stage 1 nav & slope simulation), `.trace.jsonl` recorder/differ. | Complete & tested (5 tests) |
| `crates/backlot-stage` | `manifest.toml` parser (`schema_version = 1`), semantic/SemVer/IK/Blender linter, generational `ManifestSnapshot` (with `bone_masks`) + `AnimStreamLedger` refcount differ, synchronous N-actor `SceneRunner` (2-stage locomotion + auto-derived capture radius, pre-stream & slope clearance gate, despawn/combat/death abort + `StopLayeredClip` teardown, live `keyframes` / `ik_pins` / `windows` / `OnWindow`+`OnInput`+`OnMeter` edges / additive `bone_masks`, posture-state BFS `find_posture_transition_path`, continuous `intensity` scaling), hardened 6-step analytic Two-Bone IK solver, persistent `AlignmentNudgeStore` (`nudge.rs`). | Complete & tested (8 tests) |
| `crates/backlot-cast` | Off-thread `1Hz` ambient NPC sim (`ActorSim` + lock-free `CastReadView`), SplitMix64 `PersonalityTraits`, sanitized `CustomMeterState`, timed `status_tags`, pairwise `RelationshipMemory`, bounded LRU `ProfileRegistry`, atomic checksummed JSON sidecars (`GTASIM1` v1), filtered/cooldown witness alerts & combat/downed/ragdoll/despawn emergency aborts. | Complete & tested (4 tests) |
| `crates/backlot-sdk` | Versioned C-ABI v0.1 (`include/plugin_sdk.h`), `libloading` cross-platform dynamic plugin loader (`loader.rs` — `.dylib` on macOS, `.dll` on Windows PC) with `catch_unwind` host trampolines & safe drop order, `HookDispatcher` (priority chaining, re-entrancy guard, `catch_unwind` + panic circuit breaker), hardened vendored Lua 5.4 (`mlua 0.10` `StdLib::ALL_SAFE`, lossless 64-bit hashes) sandbox. | Complete & tested (4 tests) |
| `crates/backlot-scan` | Offline IDA wildcard `AobPattern` scanner (`scan_unique` refuses ambiguity with 2-hit early exit), `SignatureChain` fallbacks, checked `resolve_rel32`, validated PE32+ `TimeDateStamp`/`SizeOfImage` parser, `OffsetCache`. | Complete & tested (2 tests) |
| `crates/backlot-native` | Windows-gated (`#[cfg(target_os = "windows")]`) RAGE 9 signature table stub (`RAGE9_SIGNATURE_CHAINS`) and future live game bridge. | Scaffolded (0 tests) |
| `crates/backlot-asi` | `cdylib` composition root (`panic = "unwind"`, `MockBridge` excluded from non-test builds), `RuntimeHost<B: GameBridge>` with `guarded_tick`, off-thread `1Hz` `CastWorker` over `triple_buffered_snapshot` + `command_queue_pair`, routed `SimProposal` emergency aborts & `HookDispatchContext` deferred actions, `AlignmentNudgeStore` + sidecar persistence, zero-alloc 256-entry JSON `CrashRingBuffer`, conservative Windows SP/anti-cheat gate. | Complete & tested (5 tests) |
| `crates/backlot-cli` | Dual-format (`--format human\|json`) CLI: `lint`, `ik-probe`, `sim`, `diff`, `inspect-save`, `abi-check`, `conformance` (supports `.dylib`/`.dll`/`.so`), `smoke-mock`, and browser **Backlot Live Studio** (`studio` on `127.0.0.1:7878`). | Complete & tested (1 test) |
| `schemas/manifest.schema.json` | JSON Schema Draft 2020-12 for `manifest.toml` (incl. `PostureState`, `approach`, `ik_pins`, `windows`, `keyframes`). | Up to date |
| `templates/sample-anim-pack/manifest.toml` | 2 linted sample scenes (`cqc_wall_pin`, `cqc_punch_combo`) with posture tags and `[scenes.approach]` override example. | Up to date |
| `templates/sample-plugin-{rust,cpp,csharp,lua}` | Starter plugin templates (`sample-plugin-cpp/plugin.cpp` verified compiled to `.dylib` and passing `backlot-cli conformance`). | Up to date |
| `tools/blender/backlot_export.py` | Dual-mode Blender 4.x/5.x add-on (`N-Panel -> Backlot` + `File -> Export` + Add-on Preferences + one-click **Preview in Backlot Studio**) & zero-dep Python CLI (`--demo-export --lint`). Extracts `win:` windows, animated `IKPIN_*` `backlot_weight` F-Curves (Blender 4.x & 5.x slotted Actions), and `SKEL_ROOT` root-motion velocity. Verified live in Blender 5.3.0 + `backlot-cli lint`/`sim`. | Up to date (v0.2.0) |
| `docs/ARCHITECTURE_HANDOFF.md` | Deep architectural spec + Sections 7–8 (locked invariants & dual-audience debugging tools). | Reference |
| `docs/BLENDER_RIG_SPEC.md` | Canonical `rage9_biped_v1` rig hierarchy, coordinate contract (`z_up_rh`, `-Y`, `1.0 m`, `30 fps`), and Blender tagging conventions. | Up to date |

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
cargo test --workspace && cargo clippy --workspace --all-targets -- -D warnings

# 2. Launch Backlot Live Studio (live manifest.toml hot-reload, walk-in, intensity, nudges, JSON log copy)
cargo run -p backlot-cli -- studio --pack templates/sample-anim-pack/manifest.toml

# 3. Verify Blender exporter -> backlot-cli lint pipeline
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo
cargo run -p backlot-cli -- lint /tmp/backlot-blender-demo/manifest.toml --format json

# 4. Verify C++17 native C-ABI plugin conformance (macOS .dylib; same loader loads .dll on Windows)
clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
cargo run -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json
```

---

## 4. Recommended Next Milestones for Antigravity

1. **Windows Cross-Compile & CI Pipeline:** Add a `x86_64-pc-windows-gnu` (or `msvc` GitHub Actions) check to verify `backlot-asi` builds a valid `.asi`/`.dll` and `backlot-native` compiles cleanly under `#[cfg(target_os = "windows")]`.
2. **`backlot-native` RAGE 9 Bridge Scaffolding:** Flesh out the `GameBridge` implementation in `crates/backlot-native` behind `#[cfg(target_os = "windows")]` mapping `NavigateToAnchor`, `PlayLayeredClip`, `SnapshotActorAppearance`/`RestoreActorAppearance` (async pooled `Outfit` handles), `SetTwoBoneIkPin`, and `check_spatial_clearance` to RAGE 9 native/hook stubs.
3. ~~**Blender Exporter Phase 2:**~~ *(Completed & verified in Blender 5.3.0 — `IKPIN_*` F-Curve sampling, `win:` markers, `SKEL_ROOT` root-motion velocity, `File -> Export` hook, `backlot-cli` auto-discovery, and N-Panel Studio preview button.)*
4. **OAR-Style Partial Overrides & Cinematic Camera:** Support pack-level partial clip/facial/audio overrides without cloning entire scenes, plus a collision-raycasted spring-arm camera controller command in `backlot-bridge`/`backlot-stage`.
5. **Save/Load & Despawn Recovery:** Wire `AlignmentNudgeStore` persistence and mid-scene save/load / ped-stream-out auto-recovery into `RuntimeHost` (`backlot-asi`).
