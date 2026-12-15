# Backlot

[![CI](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml/badge.svg)](https://github.com/fallenclocks/backlot/actions/workflows/ci.yml)
![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)
![Target](https://img.shields.io/badge/target-RDR2%20Story%20Mode-orange)
![ABI](https://img.shields.io/badge/C--ABI-v0.12-informational)
![Stage](https://img.shields.io/badge/status-0.1.0--preview-yellow)
![Mode](https://img.shields.io/badge/mode-single--player%20only-green)

**Backlot is a single-player animation framework in development for Red Dead Redemption 2 Story Mode.** Its goal is to adapt authored performances to different characters and environments while preserving contact and timing. The first end-to-end milestone is a seated cup handoff, from Blender preview to in-game playback and cleanup.

**Current direction** · Follow the [animation roadmap](ANIMATION_ROADMAP.md) and [#38](https://github.com/fallenclocks/backlot/issues/38) for implementation order. Prioritize RDR2 Story Mode playback and the shared headless solver. Keep Backlot builds independent of private host code. The existing workspace describes today's integration. GTA VI and Fable are unverified targets.

> **Documentation Site:** [https://backlot-docs.clocks.workers.dev](https://backlot-docs.clocks.workers.dev)
>
> **Where it stands (`0.1.0-preview`):** GTA VI PC is not released yet, and **no prebuilt player release zip is published yet** (watch [GitHub Releases](https://github.com/fallenclocks/backlot/releases)). Everything below runs offline against a mock game today, and much of it is also wired into **Red Dead Redemption 2 (`RDR2.exe`) Story Mode** as an active testbed — including **`live-verified`** zero-restart `BacklotCore.dll` hot-reloading (`#12`, `Gen 1 -> Gen 2 -> Gen 3` on 2026-12-07 with `5/5` `live smoke` and DX12 readback), a 10/10 unattended `live cycle` harness pass on 2026-12-06 ([archived evidence](docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md)), and a manual session note ([what was seen](docs-internal/audits/2026-12-06-animation-and-contact-audit.md#seen-in-the-game-on-2026-12-06)) — while most gameplay and animation features remain `wired-but-unverified` or `offline-only`. See [Project Status](#project-status).

---

## What You Can Build

- **Choreographed multi-character scenes**: grappling, martial-arts combos, social encounters, vehicle interactions. Scenes branch on player input, parry windows, and NPC state.
- **Check how characters fit together.** Compare foot drift and contact gaps across different heights in the offline audit. Verify the fit separately in the game.
- **A living world**: NPCs that remember favors and grudges, track custom meters (stamina, composure, injuries, reputation), and react to witnesses.
- **Compatibility add-ons**: swap one animation, camera angle, or audio cue in someone else's pack with a tiny conditional override, no cloning required.
- **Gameplay plugins**: input overrides, interaction prompts, radial-wheel entries, and HUD meters registered through a safe SDK, with no DirectX or memory-offset work.

---

## Pick Your Track

| I am a... | Start here | You get |
| :--- | :--- | :--- |
| **Animator / pack maker** | [Review your first pair](docs/src/content/docs/animators/first-pair.md) · [Animator & Pack Creator Guide](https://backlot-docs.clocks.workers.dev/animators/animator-guide/) | 1-click Blender exporter (`create_starter_rig.py`, BVH/Mixamo import), `manifest.toml` scenes, typed `[sockets]`, `[contact_profiles]`, `[[contact_drivers]]`, `[[spring_bones]]`, `[garment_states]`, `.bsdf` SDFs, `backlot-cli audit`, **Backlot Live Studio** |
| **Lua / framework modder** | [Plugin SDK Guide](https://backlot-docs.clocks.workers.dev/plugins/plugin-sdk-guide/) · [Lua Reference](https://backlot-docs.clocks.workers.dev/plugins/lua-api-reference/) · [Cookbook](https://backlot-docs.clocks.workers.dev/plugins/lua-cookbook/) | Sandboxed Lua 5.4 (`93` `host.*` APIs incl. `host.log`, `27` tiered/mutable hooks, `types/backlot.lua`), sync RPC (`export`/`call_export`), 1-line `play_clip`, native prompts (`register_native_prompt`), live MCM menu getters (`get_menu_*`), `plugin.toml`, declarative `menu.toml`, scoped leases (`appearance`) & consequences, `conformance` |
| **Native C++ / Rust dev** | [Plugin SDK Guide](https://backlot-docs.clocks.workers.dev/plugins/plugin-sdk-guide/) · [Headers](include/README.md) | C-ABI `v0.12` (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot-plugin-abi`), `AddressLib`, `NativeCrossmap` |
| **Player / modpack curator** | [Player & Modpack Guide](https://backlot-docs.clocks.workers.dev/start/player-guide/) | Drop-in `Backlot/packs` & `Backlot/plugins`, `backlot-loader`, persistent `%LOCALAPPDATA%\Backlot`, `overrides.toml`, `menu_settings.json` |
| **Core contributor / AI agent** | [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/) · [Crate Map](crates/README.md) · [Discovery Playbook](https://backlot-docs.clocks.workers.dev/contributing/discovery-playbook/) · [AI Index (`llms.txt`)](https://backlot-docs.clocks.workers.dev/llms.txt) | 4-layer platform roadmap, 16-crate acyclic DAG (dependency tiers T0–T5), RAGE 8/9 discovery & interception playbook, `schemas/*.schema.json`, `roadmap.md`, `publishing.md`, CI |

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

- **Single-player only.** A fail-closed, three-state gate: Backlot only probes the session until single-player has been proved for `30` consecutive ticks, and it stops for the rest of the game session the moment an Online session or anti-cheat module is seen. "Cannot tell" counts as unsafe. See the [Player Guide](https://backlot-docs.clocks.workers.dev/start/player-guide/#5-single-player-safety-gate--clean-teardown).
- **Your saves are untouched.** Backlot never writes GTA's native save format. NPC memory is designed to live in separate, checksummed sidecar files. *Today the in-game session does not write or read those files yet, so NPC memory lasts only until the game exits.*
- **Crashes stay contained.** Failing Lua callbacks and panicking host-dispatched hook closures are caught and auto-disabled by a circuit breaker instead of taking down the game, while native C-ABI plugin templates wrap their exports (`catch_unwind` / `try-catch`) to prevent unwinding across `extern "C"`.
- **Clean teardown.** Scenes are built to restore outfits, collisions, AI locks, cameras, and streamed animations when they end, abort, or are interrupted by combat. *Two exceptions today: after the safety gate trips, Backlot deliberately makes no further game calls, so nothing it changed is restored; and save/load recovery is not yet called by the in-game session. Exact outfit snapshot/restore is still open work.*
- **No file overwrites.** Packs load side by side with SemVer dependency and conflict resolution, so mods don't fight each other.

---

## Project Status

Three labels are used across the docs, defined in [Roadmap & Stage Tracker](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#status-labels):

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

The full per-feature breakdown and a list of confirmed gaps are in [Roadmap & Stage Tracker](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#known-gaps). Until the game ships, everything runs against a deterministic headless mock bridge, so you can author and test packs and plugins today.

---

## Quickstart

Requires [Rust (stable)](https://rustup.rs/). Python 3 is needed only for the Blender exporter demo.

### Optional PowerShell quickstart for animators

From the checkout root, build the CLI and run two local commands to create and review a pair. Use a fresh `motion-demo/hello` folder. No game or Blender installation is needed.

```powershell
cargo build --profile dev-fast -p backlot-cli
if ($LASTEXITCODE -ne 0) { throw "CLI build failed" }
$cli = (Resolve-Path ".\target\dev-fast\backlot-cli.exe").Path
& $cli new pair hello --dir "./motion-demo"
if ($LASTEXITCODE -ne 0) { throw "Could not create the pair" }
& $cli audit "./motion-demo/hello" --expect "./motion-demo/hello/expectations.toml" --review "./motion-demo/review.html" --matrix full --fps 60 --format json
```

Open `motion-demo/review.html` locally. Then [edit the turn with `key-clip` and catch the change](docs/src/content/docs/animators/first-pair.md#edit-the-turn-and-catch-the-change).

### Other development commands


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

Browse the searchable docs site at **[https://backlot-docs.clocks.workers.dev](https://backlot-docs.clocks.workers.dev)** (Markdown sources live under `docs/src/content/docs/`):

- **Start Here:** [Player & Modpack Guide](https://backlot-docs.clocks.workers.dev/start/player-guide/) · [Player Troubleshooting](https://backlot-docs.clocks.workers.dev/start/troubleshooting/) · [Your First Mod in 5 Minutes](https://backlot-docs.clocks.workers.dev/start/quickstart-first-mod/) · [Packaging & Publishing Your Mod](https://backlot-docs.clocks.workers.dev/start/packaging-your-mod/)
- **Animators & Custom Bodies:** [Animator & Pack Creator Guide](https://backlot-docs.clocks.workers.dev/animators/animator-guide/) · [Blender, Overrides & Layers](https://backlot-docs.clocks.workers.dev/animators/blender-and-overrides/) · [Lint & Audit Reference](https://backlot-docs.clocks.workers.dev/animators/lint-and-audit-reference/) · [Body & Wardrobe Override Guide](https://backlot-docs.clocks.workers.dev/animators/body-wardrobe-override-guide/) · [Custom Body Framework](https://backlot-docs.clocks.workers.dev/animators/custom-body-framework-guide/) · [Blender Rig Spec](https://backlot-docs.clocks.workers.dev/animators/blender-rig-spec/)
- **Plugins & Scripting:** [Plugin SDK Guide](https://backlot-docs.clocks.workers.dev/plugins/plugin-sdk-guide/) (`C-ABI v0.12`, `39` vtable fns, `27` hooks) · [Lua 5.4 API Reference](https://backlot-docs.clocks.workers.dev/plugins/lua-api-reference/) (`93` `host.*` APIs) · [Lua 5.4 Modder Cookbook](https://backlot-docs.clocks.workers.dev/plugins/lua-cookbook/) (`14` CI-tested recipes) · [RAGE World Primitives SDK](https://backlot-docs.clocks.workers.dev/plugins/rage-world-primitives-sdk/) · [LuaLS Types](types/backlot.lua)
- **Architecture & Contributing:** [Contributor Guide & Crate Map](https://backlot-docs.clocks.workers.dev/contributing/getting-started/) · [Live QA Guide (RDR2)](https://backlot-docs.clocks.workers.dev/start/live-qa-guide/) · [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/) · [Roadmap & Stage Tracker](https://backlot-docs.clocks.workers.dev/contributing/roadmap/) · [Discovery Playbook](https://backlot-docs.clocks.workers.dev/contributing/discovery-playbook/) · [Binary Formats](https://backlot-docs.clocks.workers.dev/reference/binary-formats/) · [Glossary](https://backlot-docs.clocks.workers.dev/reference/glossary/) · [Contributing](CONTRIBUTING.md)
- **AI Agents & Schemas:** [AI Agent Index (`llms.txt`)](https://backlot-docs.clocks.workers.dev/llms.txt) · [Full AI Bundle (`llms-full.txt`)](https://backlot-docs.clocks.workers.dev/llms-full.txt) · [Historical Stage 10C Spec](docs-internal/future/sdk-primitives-roadmap.md)

---

## Under the Hood

Backlot is organized as a **16-crate acyclic Rust workspace** (`T0`–`T5`, enforced by `workspace_layers`). See **[crates/README.md](crates/README.md)** for the full dependency graph and per-crate breakdown:

| Area | Path | Summary |
| :--- | :--- | :--- |
| **Workspace Crates (`16`)** | [`crates/README.md`](crates/README.md) | `T0`–`T5` acyclic DAG: `backlot-plugin-abi` (`C-ABI v0.12`, `39` fns), `backlot-menu`, `backlot-bridge`, `backlot-scan`, `backlot-loader`, `backlot-vfs`, `backlot-audio`, `backlot-sdk` (`93` Lua `host.*` APIs), `backlot-menu-asi`, `backlot-native`, `backlot-stage`, `backlot-cast`, `backlot-asi` (pinned `Backlot.asi` shim), `backlot-runtime`, `backlot-core` (hot-reloadable `BacklotCore.dll`), `backlot-cli` (`33` subcommands) |
| **Showcase Packs & PoCs** | [`showcase/living-world/`](showcase/living-world/README.md) · [`showcase/phase1-pocs/`](showcase/phase1-pocs/README.md) | Living-World demo pack + RDR2 Phase 1 PoCs |
| **Blender Add-ons & Rigging** | [`tools/blender/`](tools/blender/README.md) | Blender 4.x / 5.x `.bclip`, `.bsdf`, and `manifest.toml` exporter |
| **SDK Headers, Types & Schemas** | [`include/`](include/README.md) · [`types/backlot.lua`](types/backlot.lua) · `schemas/` | `plugin_sdk.h` (`C-ABI v0.12`), `backlot_sdk.hpp`, `backlot_menu.h`, LuaLS stubs, and `5` JSON Schemas |
| **Starter Templates (`6`)** | [`templates/`](templates/README.md) | Animation pack, override pack, Lua, C++17, Rust `cdylib`, and menu mod starters |

---

## License

Dual-licensed under `MIT OR Apache-2.0`.
