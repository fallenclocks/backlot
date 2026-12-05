# CLAUDE.md — Backlot North Star & Engineering Guide

> **Canonical Sources:** [`AGENTS.md`](AGENTS.md) holds the full custom-body/Blender rules & engineering standards; [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`docs/ROADMAP.md`](docs/ROADMAP.md) hold the deep architectural specs. If you are asked to audit Backlot for missed work or mock/live gaps, follow [`docs/NORTHSTAR_AUDIT_PROMPT.md`](docs/NORTHSTAR_AUDIT_PROMPT.md).

## North Star Mission
Backlot (`c:\dev\backlot`) is an open-source (`MIT OR Apache-2.0`), **strictly single-player** universal modding platform for **Windows `x86_64` RAGE 8 (`RDR2.exe` Story Mode testbed)** -> **RAGE 9 (`GTA VI`)** with local, consensual adult 3D animation, soft-tissue biomechanics, corridor SDF, and custom-body tooling (`z_up_rh`: `-Y` forward, `+Z` up, `+X` character left, meters).

It eliminates the four walls that held back legacy GTA V / RDR2 modding:
1. **Virtual Asset Mounting & Lazy XML Patching (`backlot-vfs`):** `BacklotFiDevice` + tree-preserving `.ymt`/`.meta` deltas + `PoolAdjustmentPlan` (zero `.rpf` / `dlclist.xml` surgery).
2. **Self-Healing Single Script-Fiber Bridge (`backlot-scan` + `backlot-native`):** `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), `dump-anchors`, `auto-sig`, SEH/VEH guards, single script-fiber ownership.
3. **1-Click Modpacks & Split Storage:** `<GAME_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`, USVFS/MO2/Vortex clean load order, and VEH crash-blame attribution.
4. **Composable Creative & World Primitives:** `.bclip` + 6-DoF IK + `.bsdf` corridors, live F4/F9 HUD & Pose Composer, `QuestGraph` & `WorldChronicle`, 3D audio/lip-sync, and **C-ABI v0.10** + Lua 5.4 `host.*`.

## 4-Layer Architecture (15 Acyclic Crates)
- **Layer 0:** `backlot-loader`, `backlot-scan`, `backlot-native` (detours, `scrNativeCallContext`, `crSkeleton`/`crFrame` hooks, DX12/Vulkan overlay).
- **Layer 1:** `backlot-bridge`, `backlot-vfs`, `backlot-audio`, `backlot-runtime` (`WorldSnapshot`, `BacklotFiDevice`, 3D audio, `RuntimeHost`, cosaves, IPC).
- **Layer 2:** `backlot-plugin-abi` (zero-dep `#[repr(C)]`, `ABI_MAJOR=0`, `ABI_MINOR=10`), `backlot-sdk` (sandboxed Lua 5.4 `host.*`, strict `docs_parity`).
- **Layer 3:** `backlot-stage`, `backlot-cast`, `backlot-menu` (`serde`-only standalone), `backlot-menu-asi` (`BacklotMenu.asi`).
- **Entrypoints & CLI:** `backlot-asi` (`Backlot.asi`), `backlot-cli` (`audit`, `calibrate-mesh`, `import-motion`, `physics-test`, `conformance`, `package`, `studio`, `live smoke`, `live screenshot`).

## Non-Negotiable Rules
- **Native-First Rendering (`VS2`/`VS3`):** Post-Present DX12 3D custom-mesh rendering is `DebugCutawayOnly`; shipping deformation (`backlot_tier2_deform.hlsl` + `CSMainVelocity`) and wardrobe layering belong in RAGE's G-buffer and `fiDevice` VFS.
- **100% Native Vanilla Compatibility (`T1A`–`T2B`):** Interaction-mesh retargeting, Havok affordances, contact-preserving transitions, procedural life, strain micro-materials, direct touch, and XPBD tethers must work on native vanilla ped meshes as well as custom bodies.
- **Platform Primitives Over Hardcoding (`VS4`):** Keep physics/law/event/environment capabilities composable primitives in SDK/Lua (`Observe & Layer, Never Hijack`).
- **Real-Time & Safety Invariants:** Zero heap allocation or blocking locks on script-fiber hot paths; fail-closed Online/anti-cheat gate; SEH/VEH `try_read_mem`; owner-scoped RAII teardown on hot-reload/unload.
- **C-ABI & Docs Parity:** Any Lua `host.*` addition MUST match 1:1 across [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/lua-api-reference.md`](docs/lua-api-reference.md), and [`docs/llms-full.txt`](docs/llms-full.txt) (enforced by `docs_parity` test).
- **Blender & Custom Body Contract:** Follow [`AGENTS.md`](AGENTS.md) Sections 7–8 (CC0 `v1.4.1` base meshes, 3-island harmonic arm repose + DQS, zero-morph rest, 15 `MORPH_CHANNELS`, `>= 20 mm` rest / `>= 10 mm` dilated rectovaginal septum, ray-cast mouth bag, offscreen OpenGL PNG QA).

## Current Status Snapshot (`main`)
- **Offline Core/SDK/CLI/Tests Shipped (Pending Live `RDR2.exe` QA):** Epics `#19`–`#22` (`VS1`–`VS4`), `#23`–`#26` (`T1A`–`T2B`), `#27` (`T3`), `#6` (F4 `"Inspector & Logs"` + F9 `"LIVE INSPECTOR & LOGS"` strip), `#7` (prompt owner routing, `OnL2Prompt` visibility, `"More..."` pagination), `#11` (`backlot-cli live smoke` & `live screenshot`).
- **Remaining Offline Work Known:** Issue `#12` (split hot-reloadable `BacklotCore.dll` shim) and remaining `#8` Sprint A–D parity items (e.g., Honor visual bar/chime, exact outfit snapshot/restore, native `player_cash_cents`/`world_reputation` reading on `Win32Rage9Ops`, `frontier-encounters`/`camp-girls`/`living-world` smoke load), plus live `RDR2.exe` wiring/QA for `#2`, `#4`, `#5`, `#13`–`#16`, `#19`–`#27`.

## Build, Verify & Git Commands (Windows PowerShell 5.1)
- Always chain with `; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }` (never `&&`).
- Lint & test:
  ```powershell
  cargo clippy --workspace --all-targets -- -D warnings; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  cargo test --profile dev-fast --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  python tools/blender/test_backlot_body_kit.py
  ```
- Never commit anything under `.cache/`. Leave GitHub issues requiring retail `RDR2.exe` Story Mode verification open (`[-]`) until verified live via `backlot-cli live smoke` & visual inspection.
