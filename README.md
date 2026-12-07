# Backlot

[![CI](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml/badge.svg)](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
![Target](https://img.shields.io/badge/target-GTA%20VI%20PC%20(RAGE%209)-orange)
![ABI](https://img.shields.io/badge/C--ABI-v0.12-informational)
![Stage](https://img.shields.io/badge/status-0.1.0--preview-yellow)
![Mode](https://img.shields.io/badge/mode-single--player%20only-green)

**Backlot is a modding platform for Grand Theft Auto VI (single-player).** Build multi-character scenes in Blender, give NPCs memory and moods that persist across saves, and extend the game with plugins in C++, Rust, or Lua. Drop packs and plugins into folders and they just work, without overwriting game files.

> **Documentation Site:** [https://backlot-docs.clocks.workers.dev](https://backlot-docs.clocks.workers.dev)
>
> **Where it stands:** this is a pre-release. Everything below is implemented and tested offline against a mock game. Much of it is also wired into RDR2 Story Mode (the testbed), including a 10/10 unattended `live cycle` harness pass on 2026-12-06 ([archived evidence](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md)), alongside a manual session note ([what was seen](docs-internal/audits/2026-12-06-animation-and-contact-audit.md#seen-in-the-game-on-2026-12-06)), though **no feature is labelled live-verified yet**. [Project Status](#project-status) says which parts are which.

---

## What You Can Build

- **Choreographed multi-character scenes**: grappling, martial-arts combos, social encounters, vehicle interactions. Scenes branch on player input, parry windows, and NPC state.
- **Characters that fit each other**: scenes automatically adapt to different heights (5'0" vs. 6'5") without stretching meshes or floating feet.
- **A living world**: NPCs that remember favors and grudges, track custom meters (stamina, composure, injuries, reputation), and react to witnesses.
- **Compatibility add-ons**: swap one animation, camera angle, or audio cue in someone else's pack with a tiny conditional override, no cloning required.
- **Gameplay plugins**: input overrides, interaction prompts, radial-wheel entries, and HUD meters registered through a safe SDK, with no DirectX or memory-offset work.

---

## Pick Your Track

| I am a... | Start here | You get |
| :--- | :--- | :--- |
| **Animator / pack maker** | [Animator & Pack Creator Guide](docs/src/content/docs/animators/animator-guide.md) | 1-click Blender exporter (`create_starter_rig.py`, BVH/Mixamo import), `manifest.toml` scenes, typed `[sockets]`, `[contact_profiles]`, `[[contact_drivers]]`, `[[spring_bones]]`, `[garment_states]`, `.bsdf` SDFs, `backlot-cli audit`, **Backlot Live Studio** |
| **Lua / framework modder** | [Plugin SDK Guide](docs/src/content/docs/plugins/plugin-sdk-guide.md) · [Lua Reference](docs/src/content/docs/plugins/lua-api-reference.md) | Sandboxed Lua 5.4 (`93` `host.*` APIs incl. `host.log`, `27` tiered/mutable hooks, `types/backlot.lua`), sync RPC (`export`/`call_export`), 1-line `play_clip`, native prompts (`register_native_prompt`), live MCM menu getters (`get_menu_*`), `plugin.toml`, declarative `menu.toml`, scoped leases (`appearance`) & consequences, `conformance` |
| **Native C++ / Rust dev** | [Plugin SDK Guide](docs/src/content/docs/plugins/plugin-sdk-guide.md) · [Headers](include/README.md) | C-ABI `v0.12` (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot-plugin-abi`), `AddressLib`, `NativeCrossmap` |
| **Player / modpack curator** | [Player & Modpack Guide](docs/src/content/docs/start/player-guide.md) | Drop-in `Backlot/packs` & `Backlot/plugins`, `backlot-loader`, persistent `%LOCALAPPDATA%\Backlot`, `overrides.toml`, `menu_settings.json` |
| **Core contributor / AI agent** | [Universal Architecture](docs/src/content/docs/contributing/architecture.md) · [Crate Map](crates/README.md) · [Discovery Playbook](docs/src/content/docs/contributing/discovery-playbook.md) · [AI Index (`llms.txt`)](docs/llms.txt) | 4-layer platform roadmap, 15-crate acyclic DAG (dependency tiers T0–T5), RAGE 8/9 discovery & interception playbook, `schemas/*.schema.json`, `roadmap.md`, `publishing.md`, CI |

---

## How It Fits Together

```mermaid
flowchart LR
    A["Blender<br/>(scenes, IK pins, markers)"] --> P["/packs<br/>manifest.toml + overrides"]
    L["/plugins<br/>C++ / Rust / Lua"] --> R
    P --> R["Backlot Runtime<br/>scenes, IK, NPC memory, hooks"]
    R --> G["GTA VI (single-player)"]
    R --> S["Live Studio + CLI<br/>preview, lint, simulate"]
```

---

## Safety Guarantees

These are the design guarantees. They are enforced by offline tests; none has been verified in a running game yet, and the exceptions that exist today are stated with each one.

- **Single-player only.** A fail-closed, three-state gate: Backlot only probes the session until single-player has been proved for `30` consecutive ticks, and it stops for the rest of the game session the moment an Online session or anti-cheat module is seen. "Cannot tell" counts as unsafe. See the [Player Guide](docs/src/content/docs/start/player-guide.md#5-single-player-safety-gate--clean-teardown).
- **Your saves are untouched.** Backlot never writes GTA's native save format. NPC memory is designed to live in separate, checksummed sidecar files. *Today the in-game session does not write or read those files yet, so NPC memory lasts only until the game exits.*
- **Crashes stay contained.** Failing Lua callbacks and panicking host-dispatched hook closures are caught and auto-disabled by a circuit breaker instead of taking down the game, while native C-ABI plugin templates wrap their exports (`catch_unwind` / `try-catch`) to prevent unwinding across `extern "C"`.
- **Clean teardown.** Scenes are built to restore outfits, collisions, AI locks, cameras, and streamed animations when they end, abort, or are interrupted by combat. *Two exceptions today: after the safety gate trips, Backlot deliberately makes no further game calls, so nothing it changed is restored; and save/load recovery is not yet called by the in-game session. Exact outfit snapshot/restore is still open work.*
- **No file overwrites.** Packs load side by side with SemVer dependency and conflict resolution, so mods don't fight each other.

---

## Project Status

Three labels are used across the docs, defined in [`roadmap.md`](docs/src/content/docs/contributing/roadmap.md#status-labels):

- **offline-only**: implemented and tested against mocks; nothing reaches the live game (or the live backend forwards the call to a stub).
- **wired-but-unverified**: a code path into the live game exists, but no per-feature in-game verification is recorded.
- **live-verified**: a dated per-feature in-game verification is recorded in this repository. **No feature has this label yet.**

| Area | Status | What that means today |
| :--- | :--- | :--- |
| Authoring and offline tooling: Blender exporter, `lint`, `audit`, `sim`, `conformance`, 3D Live Studio, the headless mock bridge | offline-only | Works today without the game. This is the supported way to author and test packs and plugins. |
| Scene engine: `.bclip`, Multi-Chain 6-DoF IK, `.bsdf`, grounding, `play_clip`, soft-tissue and contact solvers on the CPU | wired-but-unverified | Solved poses are written to RDR2 through a `crSkeleton` hook. |
| Plugin platform: C-ABI `v0.12`, Lua sandbox, multi-pack loading, hot-reload, menu and overlay, Studio IPC | wired-but-unverified | Loaded and ticked by the in-game session. |
| Live backend: dual-mode `Win32Rage9Ops` (`ScriptHookRdr2` fiber or `DirectRage`), DX12/Vulkan overlay, `backlot-loader` | wired-but-unverified | Many operations still forward to a recording stub. Plugins can query seven live capabilities by name (Lua `supports`, C-ABI `query_capability`). |
| Three-state single-player safety gate with staged hook arming | wired-but-unverified | Verified end-to-end in `live cycle` boot harness (`2026-12-06`); trip path tested offline only. |
| Custom-body drawing | wired-but-unverified | DX12 only, drawn after the game's frame as a debug cutaway, not in the game's lighting. |
| `backlot-cli live smoke`, `live screenshot`, `live cycle` | wired-but-unverified | They talk to a running game. An unattended `live cycle` pass (10/10 steps, `5/5` `live smoke`, screenshot) against retail `RDR2.exe` is archived in [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md). |
| NPC memory persistence, save/load recovery, wearables and police-description matching, game-clock timers, Honor/reputation | offline-only | The in-game session does not save or load the sidecar, and the live snapshot does not supply the data these need. |
| Native G-buffer soft-tissue deformation (`VS2`), `fiDevice` asset mounting and XML patching (`backlot-vfs`, `VS3`), Euphoria/event/environment primitives (`VS4`) | offline-only | No hook into the game's renderer or asset loader exists yet, and most world-primitive calls end in a recording stub. |
| GTA VI (`rage9`) | planned | Blocked on the PC release; all GTA VI signatures are placeholders. |

The full per-feature breakdown and a list of confirmed gaps are in [`roadmap.md`](docs/src/content/docs/contributing/roadmap.md#known-gaps). Until the game ships, everything runs against a deterministic headless mock bridge, so you can author and test packs and plugins today.

---

## Quickstart

Requires [Rust (stable)](https://rustup.rs/). Python 3 is needed only for the Blender exporter demo.

```bash
git clone https://github.com/fallenclocks/backlot.git
cd backlot

# Run the full test suite
cargo test --workspace

# Lint and simulate the sample packs (base pack + conditional override pack)
cargo run -p backlot-cli -- lint templates --format json
cargo run -p backlot-cli -- sim --packs-dir templates --ticks 120 --format json

# Launch Backlot Live Studio at http://127.0.0.1:7878
cargo run -p backlot-cli -- studio --packs-dir templates

# Try the Blender exporter pipeline (no Blender install required)
python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-blender-demo --lint
cargo run -p backlot-cli -- inspect-clip /tmp/backlot-blender-demo/clips/pin_enter_initiator.bclip --time 0.5 --format json

# Verify a plugin against the SDK contract
cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
```

Native plugin templates (build, then verify with `conformance`):

```bash
# C++17 (macOS)
clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
cargo run -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json

# Rust
cargo build --manifest-path templates/sample-plugin-rust/Cargo.toml
cargo run -p backlot-cli -- conformance templates/sample-plugin-rust/target/debug/libsample_plugin_rust.dylib --format json
```

On Windows, compile the C++ template with `cl /nologo /LD /std:c++17 /Iinclude templates\sample-plugin-cpp\plugin.cpp` and pass the resulting `.dll` to `conformance`.

---

## Documentation

Browse the searchable docs site at [https://backlot-docs.clocks.workers.dev](https://backlot-docs.clocks.workers.dev) or read the Markdown sources under `docs/src/content/docs/`:

- [Universal Architecture & Execution Roadmap](docs/src/content/docs/contributing/architecture.md): 4-layer Universal Game Bridge architecture, red-team guardrails, 18-archetype mod coverage, and Phase 0–4 roadmap
- [Publishing & Release Plan](docs/src/content/docs/contributing/publishing.md): Pre-Launch Creator Preview (`0.1.0-preview`) & GTA VI PC (`1.0.0`) rollout
- [Roadmap & Stage Tracker](docs/src/content/docs/contributing/roadmap.md): status labels, per-feature status (Stages 1–10C, epics), known gaps, and Stage 11 launch targets
- [Player & Modpack Guide](docs/src/content/docs/start/player-guide.md): `backlot-loader`, split storage layout, `overrides.toml`, `menu_settings.json`, logs & crash reports
- [Animator & Pack Creator Guide](docs/src/content/docs/animators/animator-guide.md): `manifest.toml`, regional body-volume retargeting, `[sockets]`, `[contact_profiles]`, `bone_to_bone` anchors, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, 1-click Blender pipeline, `backlot-cli audit`, 3D Live Studio, lint/audit codes (`E0200`–`E0229`, `E1001`–`E1007`)
- [Body & Wardrobe Override Pack Guide](docs/src/content/docs/animators/body-wardrobe-override-guide.md): zero-code typed sockets, `.bsdf` local SDF baking, `[[contact_drivers]]`, `[[spring_bones]]`, and semantic `[garment_states]`
- [Plugin SDK Guide](docs/src/content/docs/plugins/plugin-sdk-guide.md): C-ABI `v0.12` (`39` vtable functions, `27` hooks including `OnActorDamaged` / `OnMeleeImpact` / `OnWeaponFired` / `OnEntityCreated` / `OnEntityRemoved` / `OnShockingEvent`), `93` Lua `host.*` APIs (incl. `host.log` + traceback surfacing), sync RPC, `play_clip`, `menu.toml`, hotkeys, C++17 & Rust wrappers
- [Lua 5.4 API Reference & Cookbook](docs/src/content/docs/plugins/lua-api-reference.md) · [LuaLS Types (`types/backlot.lua`)](types/backlot.lua): per-function parameter/return-table reference, `11` genre recipes, and IDE autocomplete
- [SDK Primitives Expansion Plan](docs/src/content/docs/contributing/sdk-primitives-roadmap.md): Stage 10C primitives, RAGE 9 Native Partner architecture, and dual Human/AI docs strategy
- [RAGE 8 / RAGE 9 Discovery & Interception Playbook](docs/src/content/docs/contributing/discovery-playbook.md): `dump-anchors`, `auto-sig`, 10-domain hook map, live Studio IPC struct-diff probe, and RAGE 8 → RAGE 9 invariants
- [Live QA Guide](docs/src/content/docs/start/live-qa-guide.md): running a build in RDR2 Story Mode, the `live` commands, and reading the native trace
- [Troubleshooting](docs/src/content/docs/start/troubleshooting.md) · [Glossary](docs/src/content/docs/reference/glossary.md): symptoms with causes and fixes, and the terms the guides use
- [Contributing](CONTRIBUTING.md): ground rules, checks, and how to state what was verified
- [Blender Rig & Export Spec](docs/src/content/docs/animators/blender-rig-spec.md): `rage9_biped_v1` 22 canonical bones, coordinate contract, timeline markers, IK pin conventions
- [AI Agent Index (`llms.txt`)](docs/llms.txt) · [Full AI Bundle (`llms-full.txt`)](docs/llms-full.txt): compact & single-file machine-readable references for coding agents (`schemas/*.schema.json`)

---

## Under the Hood

| Crate / Path | Role |
| :--- | :--- |
| `crates/backlot-plugin-abi` | Zero-dependency pure `#[repr(C)]` C-ABI `v0.12` contract for native Rust plugins |
| `crates/backlot-menu` | Standalone `MenuHost`, `HotkeyRegistry`, `InputArbiter`, `NativeDatabindingMenuBackend` (MCM) & `CreatorOverlayState` (depends only on `serde`) |
| `crates/backlot-menu-asi` | Optional standalone `BacklotMenu.asi` exporting `include/backlot_menu.h` (`v0.2`: tabs, widgets, choices, read-only rows, live getters/setters & action draining) |
| `crates/backlot-loader` | Standalone proxy DLL loader (`version.dll` / `dinput8.dll`) with fail-closed single-player gate |
| `crates/backlot-stage` | Scene engine: `manifest.toml` parser/linter, `DirectClipPlayer` (`play_clip`), 256-track `.bclip`, `.bsdf`, inertialization, Multi-Chain 6-DoF IK & body proxies, `[contact_profiles]`, `[garment_states]`, `audit`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `EntityLeaseRegistry`, `ConsequenceRegistry` |
| `crates/backlot-cast` | Off-thread 1Hz NPC simulation with async CoW batching: 3-tier VIP identity, `GameClockTimer`, `WorldChronicle`, custom meters, status tags, checksummed save sidecars |
| `crates/backlot-sdk` | Plugin platform: C-ABI `v0.12` loader (`39` vtable functions, `27` hooks), host-mediated `RpcRegistry`, hardened Lua 5.4 sandbox (`93` `host.*` APIs), latency profiler, `menu.toml` loader, `/plugins` loader, `UiRegistry` |
| `crates/backlot-bridge` | Engine-agnostic contracts: typed domain command streams, `ResourceStreamLedger`, lifted `EventInterceptionPipeline`, handles, `WorldSnapshot`, `VehicleSnapshot`, `SkeletonMetrics`, `WearableFlags`, `PoliceBoloSnapshot`, `GameBridge`, `MockBridge` |
| `crates/backlot-native` | RAGE bridge (`Rage9Bridge`, dual-mode `Win32Rage9Ops` + `ScriptHookRdr2Exports`), MSVC `__try`/`__except` SEH C-shim, dynamic DX12/DXGI `Present`/`WndProc` detours & `OverlayFrameQueue`, wait-free `CrSkeletonWriteQueue`, `rdr2_natives` + `joaat`, `iced-x86` detours, `ScrNativeCallContext`, `BoneIdMap`, RAGE↔Backlot `basis` |
| `crates/backlot-scan` | PE32+ section/RTTI/vtable/xref analyzer, `iced-x86` `auto-sig`, 10-domain `dump-anchors`, `diff_struct_snapshots`, `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), AoB scanner |
| `crates/backlot-runtime` | Shared runtime composition root: `RuntimeHost` frame/sim loop, domain command batching, `EventInterceptionPipeline` + mutable hook dispatch, CoW cast worker, `LiveBootstrapSession`, IPC server, diagnostics |
| `crates/backlot-vfs` | Virtual asset mounts (`[[vfs_mounts]]`), load-time `.meta`/`.ymt` delta patching, `[[world_swaps]]`, `PoolAdjustmentPlan` (offline-only: no `fiDevice` hook installs it into the game yet) |
| `crates/backlot-audio` | Off-thread 3D stereo mixer with WASAPI output, `VirtualRadioRegistry`, `AudioOverrideRegistry`, viseme lip-sync |
| `crates/backlot-asi` | Thin Windows `.asi` DLL shell wrapping `backlot-runtime`: cooperative RAGE script fiber bootstrap, staged hook arming behind the three-state Online/AC safety gate |
| `crates/backlot-cli` | `32` subcommands: `new`, `watch`, `logs`, `sim-plugin`, `safe-mode`, `uninstall`, `lint`, `doctor`, `audit`, `studio`, `ik-probe`, `sim`, `inspect-save`, `inspect-clip`, `smooth-clip`, `inject`, `package`, `install`, `smoke-mock`, `diff`, `abi-check`, `conformance`, `physics-test`, `addresslib`, `auto-sig`, `dump-anchors`, `profile`, `live`, `disasm-pe`, `qa`, `calibrate-mesh`, `import-motion`. `live` talks to a running game and includes `live smoke`, `live screenshot`, and `live cycle` (10/10 harness pass archived in `docs-internal/evidence/2026-12-06-rdr2-live-cycle/`) |
| `showcase/living-world/` | Flagship Living-World demo pack & Lua plugin ([README](showcase/living-world/README.md)) |
| `showcase/phase1-pocs/` | Phase 1 RDR2 PoCs: Freecam, BVH-converted `.bclip` Floss Emote & Gameplay Sandbox ([README](showcase/phase1-pocs/README.md)) |
| `tools/blender/` | Blender 4.x / 5.x 1-click `.bclip` & `manifest.toml` exporter ([README](tools/blender/README.md)) |
| `include/` | `plugin_sdk.h` (`C-ABI v0.12`), `backlot_sdk.hpp` (C++17), `backlot_menu.h` ([README](include/README.md)) |
| `types/` | `backlot.lua` — LuaLS `---@meta` type definitions for IDE autocomplete & AI accuracy |
| `schemas/` | `5` JSON Schemas for `manifest.toml`, `plugin.toml`, `menu.toml`, `body_profile.toml`, and `rig_calibration` |
| `templates/` | 6 starter packs & plugins for animators, Lua, C++, Rust, and menu mods ([README](templates/README.md)) |

---

## License

Dual-licensed under `MIT OR Apache-2.0`.
