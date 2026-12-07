---
title: "Contributor Guide & 15-Crate Map"
description: "Prerequisites, Windows PowerShell build/check commands, guardrail tests, 15-crate T0-T5 dependency DAG, and picking an issue."
---

Backlot is an open-source (`MIT OR Apache-2.0`), strictly single-player modding platform organized as a **15-crate acyclic Rust workspace** (`unsafe_code = "deny"` at the root; `unsafe` isolated strictly to FFI/Win32 boundaries).

---

## 1. Prerequisites

* **Windows 10/11 (x64)** *(recommended for full build & live `RDR2.exe` QA)*:
  * **Rust (stable)** via [`rustup.rs`](https://rustup.rs/)
  * **Visual Studio Build Tools** with **Desktop development with C++** and **Windows SDK** *(required by `crates/backlot-native/build.rs` to compile `c_src/seh_shim.c` and `c_src/dx12_overlay_renderer.cpp`)*
  * **Python 3.10+** *(for `tools/blender/test_backlot_body_kit.py`)*
  * **Node.js 20+** *(for building/checking the Astro Starlight site under `docs/`)*
* **macOS / Linux:** Offline workspace crates (`backlot-stage`, `backlot-sdk`, `backlot-bridge`, `backlot-cast`, `backlot-vfs`, `backlot-cli`) and `docs/` build and test cleanly for CI and offline development.

---

## 2. Build, Lint & Check Commands

On Windows PowerShell 5.1, chain commands with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }` (never `&&`):

```powershell
# Full workspace clippy + tests
cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
cargo test --profile dev-fast --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

# Rustdoc check (matches CI warnings-as-errors)
$env:RUSTDOCFLAGS="-D warnings"; cargo doc --workspace --no-deps; Remove-Item Env:RUSTDOCFLAGS

# Blender / .bmesh body-kit tests (required when touching tools/blender/ or body_mesh)
python tools\blender\test_backlot_body_kit.py

# Docs build + internal link validation
Push-Location docs; $env:ASTRO_TELEMETRY_DISABLED="1"; npm.cmd run build; Pop-Location; Remove-Item Env:ASTRO_TELEMETRY_DISABLED
```

### Guardrail Tests (Run Individually)

| Test | Crate / Invocation | What It Enforces |
| :--- | :--- | :--- |
| **`workspace_layers`** | `cargo test --profile dev-fast -p backlot-cli --test workspace_layers` | Strictly acyclic `T0`–`T5` crate tiers; `backlot-native` and `backlot-stage` never depend on each other; external dep allowlists (`backlot-plugin-abi` = zero deps, `backlot-menu` = `serde` only). |
| **`docs_parity`** | `cargo test --profile dev-fast -p backlot-sdk --test docs_parity` | 1:1 parity across `lua_sandbox.rs`, `types/backlot.lua`, `lua-api-reference.md`, `docs/llms-full.txt`, `metrics.json`, `README.md`, `docs/llms.txt`, and executes every Lua block in `lua-cookbook.md`. |
| **`abi_parity`** | `cargo test --profile dev-fast -p backlot-sdk --test abi_parity` | Exact C-ABI `v0.12` vtable layout & capability IDs across `backlot-plugin-abi`, `include/plugin_sdk.h`, and docs. |
| **`schema_parity`** | `cargo test --profile dev-fast -p backlot-cli --test schema_parity` | JSON Schemas (`schemas/*.schema.json`) match serde structs and validate all `templates/` and `showcase/` samples. |
| **`hook_entry_guard_lint`** | `cargo test --profile dev-fast -p backlot-native --test hook_entry_guard_lint` | Every `extern` entry in `backlot-native`, `backlot-asi`, and `backlot-runtime` is gated or panic-contained (unless explicitly allowlisted). |

---

## 3. 15-Crate Dependency Tiers (`T0`–`T5`)

A crate may depend **only** on crates in strictly lower tiers (including dev-dependencies):

```mermaid
flowchart TD
    ABI[T0: backlot-plugin-abi] --> SDK[T1: backlot-sdk]
    MENU[T0: backlot-menu] --> SDK
    MENU --> MENUASI[T1: backlot-menu-asi]
    MENU --> RUNTIME[T4: backlot-runtime]
    BRIDGE[T0: backlot-bridge] --> VFS[T1: backlot-vfs]
    BRIDGE --> AUDIO[T1: backlot-audio]
    BRIDGE --> SDK
    BRIDGE --> NATIVE[T2: backlot-native]
    BRIDGE --> STAGE[T2: backlot-stage]
    BRIDGE --> CAST[T3: backlot-cast]
    BRIDGE --> RUNTIME
    SCAN[T0: backlot-scan] --> NATIVE
    SCAN --> RUNTIME
    SCAN --> CLI[T5: backlot-cli]
    NATIVE --> RUNTIME
    NATIVE --> ASI[T5: backlot-asi]
    STAGE --> CAST
    STAGE --> RUNTIME
    STAGE --> CLI
    CAST --> RUNTIME
    RUNTIME --> ASI
    RUNTIME --> CLI
    LOADER[T0: backlot-loader]
```

| Tier | Crates | Layer | Role |
| :---: | :--- | :---: | :--- |
| **`T0`** | `backlot-plugin-abi`, `backlot-menu`, `backlot-bridge`, `backlot-scan`, `backlot-loader` | 0–3 | Pure C-ABI `v0.12`, `serde`-only menu state, `WorldSnapshot`/`GameBridge`/`SafetyGate`, PE/RTTI/AoB/BLAL/BLCM scanner, proxy DLL (`version.dll`). |
| **`T1`** | `backlot-vfs`, `backlot-audio`, `backlot-sdk`, `backlot-menu-asi` | 1–3 | Lazy XML VFS (currently offline-only), 3D WASAPI mixer + lip-sync, plugin loader + Lua 5.4 sandbox (`93` APIs), standalone `BacklotMenu.asi` (`C-ABI v0.2`). |
| **`T2`** | `backlot-native`, `backlot-stage` *(never depend on each other)* | 0, 3 | `Win32Rage9Ops`, detours, `crSkeleton` hook, DX12/Vulkan overlays; deterministic scenes, `.bclip`, `.bsdf`, IK, contact & body-mesh solvers. |
| **`T3`** | `backlot-cast`, `backlot-asi` | 3 / Shim | 1 Hz `ActorSim`, VIP identity, `GameClockTimer`, `WorldChronicle`, `QuestGraph`, `GTASIM1` sidecars; permanent pinned `Backlot.asi` loader shim + forwarding trampolines. |
| **`T4`** | `backlot-runtime` | 1 | `RuntimeHost` tick loop, hook dispatch, IPC server (`:7879`), diagnostics & VEH crash handler. |
| **`T5`** | `backlot-core`, `backlot-cli` | Entry | Hot-reloadable `BacklotCore.dll` runtime; `backlot-cli` (`33` subcommands + Live Studio `:7878`). |

---

## 4. Picking an Issue

* **No RDR2 Windows install needed (offline / CI-friendly):**
  * Fixing remaining [Known Gaps](/contributing/roadmap/#known-gaps) that are pure Rust/safety/testable locally (e.g., removing heap allocations in `veh_handler` on fatal crashes, adding capability checks to the 7 unchecked `DirectTouch`/tether calls, or `live-cycle` shutdown IPC).
  * Authoring offline tooling, schema, CLI, or Blender improvements (`tools/blender/`).
* **Requires retail `RDR2.exe` Story Mode (live QA / RAGE discovery):**
  * Verifying `wired-but-unverified` features via [Live QA Guide](/start/live-qa-guide/) and committing dated evidence under `docs-internal/evidence/`.
  * Wiring `VS2` G-buffer (`#20`), `VS3` `fiDevice` VFS (`#21`), `VS4` live event/snapshot captures (`#22`), and Honor/cash/cosave live capture (`#8`).

Browse open issues on [GitHub Issues](https://github.com/fallenclocks/backlot/issues), and read [Universal Architecture](/contributing/architecture/) + [`AGENTS.md`](https://github.com/fallenclocks/backlot/blob/main/AGENTS.md) before making architectural changes.
