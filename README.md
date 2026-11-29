# Backlot

[![CI](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml/badge.svg)](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
![Target](https://img.shields.io/badge/target-GTA%20VI%20PC%20(RAGE%209)-orange)
![Mode](https://img.shields.io/badge/mode-single--player%20only-green)

**Backlot is a modding platform for Grand Theft Auto VI (single-player).** Build multi-character scenes in Blender, give NPCs memory and moods that persist across saves, and extend the game with plugins in C++, Rust, C#, or Lua. Drop packs and plugins into folders and they just work, without overwriting game files.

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
| **Animator / pack maker** | [Animator & Pack Creator Guide](docs/animator-guide.md) | Blender exporter, `manifest.toml` scenes, conditional `[[overrides]]`, live preview in **Backlot Live Studio** |
| **Plugin developer** | [Plugin SDK Guide](docs/plugin-sdk-guide.md) | C-ABI SDK for C++17, Rust, and C# plus sandboxed Lua 5.4, priority hooks, declarative UI/HUD |
| **Player / modpack curator** | [Player & Modpack Guide](docs/player-guide.md) | Drop-in `Backlot/packs` and `Backlot/plugins` folders, persistent `%LOCALAPPDATA%\Backlot` data, `user/overrides.toml`, quarantine |
| **Contributor** | [Under the Hood](#under-the-hood) | Crate map, architecture spec, CI |

---

## How It Fits Together

```mermaid
flowchart LR
    A["Blender<br/>(scenes, IK pins, markers)"] --> P["/packs<br/>manifest.toml + overrides"]
    L["/plugins<br/>C++ / Rust / C# / Lua"] --> R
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

| Ready today (headless on macOS and Windows) | Activates on GTA VI PC release |
| :--- | :--- |
| Scene engine, Two-Bone IK, NPC simulation | Real RAGE 9 signatures and offsets |
| Blender exporter, Live Studio, CLI tooling | Live in-game native bridge (`Win32Rage9Ops`) |
| Plugin SDK and conformance suite (C++17, Rust, C#, Lua) | Official single-player / anti-cheat detection |
| Multi-pack loading, hot-reload, save/load recovery | In-game overlay rendering |
| macOS and Windows CI | Final `rage9_biped_v1` skeleton dumps |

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

- [Roadmap & Stage Tracker](docs/ROADMAP.md): completed foundations, locked architectural decisions, and live checklists for Stages 6–9
- [Player & Modpack Guide](docs/player-guide.md): split portable/persistent storage layout, `user/overrides.toml`, and pack quarantine
- [Animator & Pack Creator Guide](docs/animator-guide.md): pack layout, dependencies and conflicts, Blender pipeline, conditional overrides, lint error reference
- [Plugin SDK Guide](docs/plugin-sdk-guide.md): C-ABI v0.3, hooks, declarative UI/HUD & `backlot-menu`, Lua sandbox, `/plugins` auto-loading
- [Blender Rig & Export Spec](docs/BLENDER_RIG_SPEC.md): `rage9_biped_v1` bones, coordinate contract, timeline markers, IK pin conventions
- [Architecture Blueprint](docs/internal/ARCHITECTURE_HANDOFF.md): crate DAG, engine bridge, hot-reload, invariants
- [Session Handoff Notes](docs/internal/ANTIGRAVITY_HANDOFF.md): current implementation state and launch-day targets

---

## Under the Hood

| Crate / Path | Role |
| :--- | :--- |
| `crates/backlot-plugin-abi` | Zero-dependency pure `#[repr(C)]` C-ABI v0.3 contract for native Rust plugins |
| `crates/backlot-menu` | Standalone `MenuHost` + `MenuFrontendBackend` (depends only on `serde`) |
| `crates/backlot-menu-asi` | Optional standalone `BacklotMenu.asi` exporting `include/backlot_menu.h` |
| `crates/backlot-loader` | Standalone proxy DLL loader (`version.dll` / `dinput8.dll`) with fail-closed single-player gate |
| `crates/backlot-stage` | Scene engine: `manifest.toml` parser and linter, `.bclip` keyframe evaluator, N-actor `SceneRunner`, Two-Bone IK (3D bone-space + sagittal fallback), conditional overrides, multi-pack loader and hot-reload watcher |
| `crates/backlot-cast` | Off-thread 1Hz NPC simulation: personality, custom meters, status tags, relationship memory, checksummed save sidecars |
| `crates/backlot-sdk` | Plugin platform: versioned C-ABI, hardened Lua 5.4 sandbox, priority hook chains, `/plugins` loader, declarative UI registry |
| `crates/backlot-bridge` | Engine-agnostic contracts: handles, world snapshots, command queue, `GameBridge`, headless `MockBridge` |
| `crates/backlot-native` | RAGE 9 bridge (`Rage9Bridge`) with script-fiber guard, x64 detours, `ScrNativeCallContext`, Day-1 runtime dumpers, and signature table |
| `crates/backlot-scan` | PE32+ section/RTTI/vtable/xref analyzer, live memory dumper, and update-resilient AoB scanner |
| `crates/backlot-asi` | Production `.asi` runtime host: hot-reload, save/load recovery, crash ring, VEH diagnostics, localhost Studio IPC, Windows `DllMain` |
| `crates/backlot-cli` | `lint`, `sim`, `ik-probe`, `diff`, `inspect-save`, `inspect-clip`, `inject`, `package`, `abi-check`, `conformance`, `smoke-mock`, `studio` |
| `showcase/living-world/` | Flagship Living-World demo pack & Lua plugin built purely on Backlot's public SDK v0.3 |
| `tools/blender/backlot_export.py` | Blender 4.x / 5.x add-on and standalone exporter |
| `include/plugin_sdk.h` | Official C/C++ plugin header |
| `schemas/manifest.schema.json` | JSON Schema for `manifest.toml` |
| `templates/` | Sample scene pack, sample override pack, and C++ / Rust / C# / Lua plugin starters |

---

## License

Dual-licensed under `MIT OR Apache-2.0`.
