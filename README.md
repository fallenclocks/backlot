# Backlot

[![CI](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml/badge.svg)](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
![Target](https://img.shields.io/badge/target-GTA%20VI%20PC%20(RAGE%209)-orange)
![ABI](https://img.shields.io/badge/C--ABI-v0.11-informational)
![Stage](https://img.shields.io/badge/status-0.1.0--preview-yellow)
![Mode](https://img.shields.io/badge/mode-single--player%20only-green)

**Backlot is a modding platform for Grand Theft Auto VI (single-player).** Build multi-character scenes in Blender, give NPCs memory and moods that persist across saves, and extend the game with plugins in C++, Rust, or Lua. Drop packs and plugins into folders and they just work, without overwriting game files.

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
| **Animator / pack maker** | [Animator & Pack Creator Guide](docs/animator-guide.md) | 1-click Blender exporter (`create_starter_rig.py`, BVH/Mixamo import), `manifest.toml` scenes, typed `[sockets]`, `[contact_profiles]`, `[[contact_drivers]]`, `[[spring_bones]]`, `[garment_states]`, `.bsdf` SDFs, `backlot-cli audit`, **Backlot Live Studio** |
| **Lua / framework modder** | [Plugin SDK Guide](docs/plugin-sdk-guide.md) · [Lua Reference](docs/lua-api-reference.md) | Sandboxed Lua 5.4 (`93` `host.*` APIs incl. `host.log`, `27` tiered/mutable hooks, `types/backlot.lua`), sync RPC (`export`/`call_export`), 1-line `play_clip`, native prompts (`register_native_prompt`), live MCM menu getters (`get_menu_*`), `plugin.toml`, declarative `menu.toml`, scoped leases (`appearance`) & consequences, `conformance` |
| **Native C++ / Rust dev** | [Plugin SDK Guide](docs/plugin-sdk-guide.md) · [Headers](include/README.md) | C-ABI `v0.11` (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot-plugin-abi`), `AddressLib`, `NativeCrossmap` |
| **Player / modpack curator** | [Player & Modpack Guide](docs/player-guide.md) | Drop-in `Backlot/packs` & `Backlot/plugins`, `backlot-loader`, persistent `%LOCALAPPDATA%\Backlot`, `overrides.toml`, `menu_settings.json` |
| **Core contributor / AI agent** | [Universal Architecture](docs/ARCHITECTURE.md) · [Crate Map](crates/README.md) · [Discovery Playbook](docs/DISCOVERY_PLAYBOOK.md) · [AI Index (`llms.txt`)](docs/llms.txt) | 4-layer platform roadmap, 12-crate acyclic DAG, RAGE 8/9 discovery & interception playbook, `schemas/*.schema.json`, `ROADMAP.md`, `PUBLISHING.md`, CI |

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

- **Single-player only.** A fail-closed gate means Backlot never activates in Online or when anti-cheat is detected.
- **Your saves are untouched.** NPC memory lives in separate, checksummed sidecar files, never in GTA's native save format.
- **Crashes stay contained.** Failing Lua callbacks and panicking host-dispatched hook closures are caught and auto-disabled by a circuit breaker instead of taking down the game, while native C-ABI plugin templates wrap their exports (`catch_unwind` / `try-catch`) to prevent unwinding across `extern "C"`.
- **Clean teardown.** Scenes always restore outfits, collisions, AI locks, cameras, and streamed animations, even on aborts, combat interrupts, or save/load.
- **No file overwrites.** Packs load side by side with SemVer dependency and conflict resolution, so mods don't fight each other.

---

## Project Status

| Ready today (CI & `rdr2_testbed` Phase 0–2 Core) | Next phases (Phases 3, 3.5 & 4 / GTA VI PC launch) |
| :--- | :--- |
| Scene engine, Multi-Chain 6-DoF IK, `.bclip` & `.bsdf`, async CoW NPC simulation, 1-line `play_clip` | `backlot-vfs` virtual `.meta`/`.ymt` delta patching, `AutoPoolAdjuster`, `QuestGraph`, `backlot-audio` (Phase 3) |
| Shared `backlot-runtime`, typed domain command streams, `ResourceStreamLedger`, C-ABI `v0.11` sync RPC & mutable event verdicts | Stage 10C remaining DX: `m.console`, `ask_text`, writable `settings.toml`, signed `store/mods.toml` + `install` (Phase 3) |
| Dual-mode `Win32Rage9Ops` (`ScriptHookRdr2` fiber + `DirectRage` SEH/VEH), lock-free `CrSkeletonWriteQueue`, unified `BacklotMenu`, DX12 overlay IR & `WndProc` hook | Live D3D12 2D/perf HUD, `backlot-cli new`/`watch`/`logs`, Pause Menu Mod/Keybind tabs, toast banners (Phase 3.5) |
| Continuous 30-tick + Online-native safety gate (`is_online_session_active`) & 9-DLL AC settle loader (`backlot-loader`) | Retail `GTA6.exe` AoB signatures, Tier-0 discovery & `v1.0.0` (Phase 4) |
| Multi-pack loading, hot-reload, save/load recovery, Blender pipeline, 3D Live Studio, CLI (`18` subcommands), [Phase 1 PoCs](showcase/phase1-pocs/README.md) | Live GPU gameplay QA on retail `RDR2.exe` hardware & GTA VI PC |

Until the game ships, everything runs against a deterministic headless mock bridge, so you can author and test packs and plugins today.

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

- [Universal Architecture & Execution Roadmap](docs/ARCHITECTURE.md): 4-layer Universal Game Bridge architecture, red-team guardrails, 18-archetype mod coverage, and Phase 0–4 roadmap
- [Publishing & Release Plan](docs/PUBLISHING.md): Pre-Launch Creator Preview (`0.1.0-preview`) & GTA VI PC (`1.0.0`) rollout
- [Roadmap & Stage Tracker](docs/ROADMAP.md): completed foundations (Stages 1–10C) and Stage 11 launch targets
- [Player & Modpack Guide](docs/player-guide.md): `backlot-loader`, split storage layout, `overrides.toml`, `menu_settings.json`, logs & crash reports
- [Animator & Pack Creator Guide](docs/animator-guide.md): `manifest.toml`, regional body-volume retargeting, `[sockets]`, `[contact_profiles]`, `bone_to_bone` anchors, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, 1-click Blender pipeline, `backlot-cli audit`, 3D Live Studio, lint/audit codes (`E0200`–`E0229`, `E1001`–`E1007`)
- [Body & Wardrobe Override Pack Guide](docs/body-wardrobe-override-guide.md): zero-code typed sockets, `.bsdf` local SDF baking, `[[contact_drivers]]`, `[[spring_bones]]`, and semantic `[garment_states]`
- [Plugin SDK Guide](docs/plugin-sdk-guide.md): C-ABI v0.11 (`36` vtable functions, `27` hooks including `OnActorDamaged` / `OnMeleeImpact` / `OnWeaponFired` / `OnEntityCreated` / `OnEntityRemoved` / `OnShockingEvent`), `93` Lua `host.*` APIs (incl. `host.log` + traceback surfacing), sync RPC, `play_clip`, `menu.toml`, hotkeys, C++17 & Rust wrappers
- [Lua 5.4 API Reference & Cookbook](docs/lua-api-reference.md) · [LuaLS Types (`types/backlot.lua`)](types/backlot.lua): per-function parameter/return-table reference, `11` genre recipes, and IDE autocomplete
- [SDK Primitives Expansion Plan](docs/sdk-primitives-roadmap.md): Stage 10C primitives, RAGE 9 Native Partner architecture, and dual Human/AI docs strategy
- [RAGE 8 / RAGE 9 Discovery & Interception Playbook](docs/DISCOVERY_PLAYBOOK.md): `dump-anchors`, `auto-sig`, 10-domain hook map, live Studio IPC struct-diff probe, and RAGE 8 → RAGE 9 invariants
- [Blender Rig & Export Spec](docs/BLENDER_RIG_SPEC.md): `rage9_biped_v1` 22 canonical bones, coordinate contract, timeline markers, IK pin conventions
- [AI Agent Index (`llms.txt`)](docs/llms.txt) · [Full AI Bundle (`llms-full.txt`)](docs/llms-full.txt): compact & single-file machine-readable references for coding agents (`schemas/*.schema.json`)

---

## Under the Hood

| Crate / Path | Role |
| :--- | :--- |
| `crates/backlot-plugin-abi` | Zero-dependency pure `#[repr(C)]` C-ABI `v0.11` contract for native Rust plugins |
| `crates/backlot-menu` | Standalone `MenuHost`, `HotkeyRegistry`, `InputArbiter`, `NativeDatabindingMenuBackend` (MCM) & `CreatorOverlayState` (depends only on `serde`) |
| `crates/backlot-menu-asi` | Optional standalone `BacklotMenu.asi` exporting `include/backlot_menu.h` (`v0.2`: tabs, widgets, choices, read-only rows, live getters/setters & action draining) |
| `crates/backlot-loader` | Standalone proxy DLL loader (`version.dll` / `dinput8.dll`) with fail-closed single-player gate |
| `crates/backlot-stage` | Scene engine: `manifest.toml` parser/linter, `DirectClipPlayer` (`play_clip`), 256-track `.bclip`, `.bsdf`, inertialization, Multi-Chain 6-DoF IK & body proxies, `[contact_profiles]`, `[garment_states]`, `audit`, `[[overrides]]`, `[[distributions]]`, `[[anim_layers]]`, `EntityLeaseRegistry`, `ConsequenceRegistry` |
| `crates/backlot-cast` | Off-thread 1Hz NPC simulation with async CoW batching: 3-tier VIP identity, `GameClockTimer`, `WorldChronicle`, custom meters, status tags, checksummed save sidecars |
| `crates/backlot-sdk` | Plugin platform: C-ABI `v0.11` loader (`36` vtable functions, `27` hooks), host-mediated `RpcRegistry`, hardened Lua 5.4 sandbox (`93` `host.*` APIs), latency profiler, `menu.toml` loader, `/plugins` loader, `UiRegistry` |
| `crates/backlot-bridge` | Engine-agnostic contracts: typed domain command streams, `ResourceStreamLedger`, lifted `EventInterceptionPipeline`, handles, `WorldSnapshot`, `VehicleSnapshot`, `SkeletonMetrics`, `WearableFlags`, `PoliceBoloSnapshot`, `GameBridge`, `MockBridge` |
| `crates/backlot-native` | RAGE bridge (`Rage9Bridge`, dual-mode `Win32Rage9Ops` + `ScriptHookRdr2Exports`), MSVC `__try`/`__except` SEH C-shim, dynamic DX12/DXGI `Present`/`WndProc` detours & `OverlayFrameQueue`, wait-free `CrSkeletonWriteQueue`, `rdr2_natives` + `joaat`, `iced-x86` detours, `ScrNativeCallContext`, `BoneIdMap`, RAGE↔Backlot `basis` |
| `crates/backlot-scan` | PE32+ section/RTTI/vtable/xref analyzer, `iced-x86` `auto-sig`, 10-domain `dump-anchors`, `diff_struct_snapshots`, `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), AoB scanner |
| `crates/backlot-runtime` | Shared runtime composition root: `RuntimeHost` frame/sim loop, domain command batching, `EventInterceptionPipeline` + mutable hook dispatch, CoW cast worker, `LiveBootstrapSession`, IPC server, diagnostics |
| `crates/backlot-asi` | Thin Windows `.asi` DLL shell wrapping `backlot-runtime`: cooperative RAGE script fiber bootstrap, MSVC VEH handler & crash attribution, continuous Online/AC safety gate |
| `crates/backlot-cli` | `18` subcommands: `lint`, `audit`, `ik-probe`, `sim`, `inspect-save`, `inspect-clip`, `inject`, `package`, `diff`, `smoke-mock`, `abi-check`, `conformance`, `addresslib`, `auto-sig`, `dump-anchors`, `profile`, `doctor`, `studio` |
| `showcase/living-world/` | Flagship Living-World demo pack & Lua plugin ([README](showcase/living-world/README.md)) |
| `showcase/phase1-pocs/` | Phase 1 RDR2 PoCs: Freecam, BVH-converted `.bclip` Floss Emote & Gameplay Sandbox ([README](showcase/phase1-pocs/README.md)) |
| `tools/blender/` | Blender 4.x / 5.x 1-click `.bclip` & `manifest.toml` exporter ([README](tools/blender/README.md)) |
| `include/` | `plugin_sdk.h` (`C-ABI v0.11`), `backlot_sdk.hpp` (C++17), `backlot_menu.h` ([README](include/README.md)) |
| `types/` | `backlot.lua` — LuaLS `---@meta` type definitions for IDE autocomplete & AI accuracy |
| `schemas/` | JSON Schemas for `manifest.toml`, `plugin.toml`, and `menu.toml` |
| `templates/` | 6 starter packs & plugins for animators, Lua, C++, Rust, and menu mods ([README](templates/README.md)) |

---

## License

Dual-licensed under `MIT OR Apache-2.0`.
