# CLAUDE.md — Backlot North Star & Engineering Guide

> **Canonical Sources:** [`AGENTS.md`](AGENTS.md) holds the full custom-body/Blender rules & engineering standards; [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and [`docs/ROADMAP.md`](docs/ROADMAP.md) hold the deep architectural specs. If you are asked to audit Backlot for missed work or mock/live gaps, follow [`docs/NORTHSTAR_AUDIT_PROMPT.md`](docs/NORTHSTAR_AUDIT_PROMPT.md).

## North Star Mission
Backlot (`c:\dev\backlot`) is an open-source (`MIT OR Apache-2.0`), **strictly single-player** universal modding platform for **Windows `x86_64` RAGE 8 (`RDR2.exe` Story Mode testbed)** -> **RAGE 9 (`GTA VI`)** with local, consensual adult 3D animation, soft-tissue biomechanics, corridor SDF, and custom-body tooling (`z_up_rh`: `-Y` forward, `+Z` up, `+X` character left, meters).

It eliminates the four walls that held back legacy GTA V / RDR2 modding:
1. **Virtual Asset Mounting & Lazy XML Patching (`backlot-vfs`):** `BacklotFiDevice` + tree-preserving `.ymt`/`.meta` deltas + `PoolAdjustmentPlan` (zero `.rpf` / `dlclist.xml` surgery).
2. **Self-Healing Single Script-Fiber Bridge (`backlot-scan` + `backlot-native`):** `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`), `dump-anchors`, `auto-sig`, SEH/VEH guards, single script-fiber ownership.
3. **1-Click Modpacks & Split Storage:** `<GAME_ROOT>/Backlot/{packs,plugins}` + `%LOCALAPPDATA%\Backlot\{user,saves,logs}`, USVFS/MO2/Vortex clean load order, and VEH crash-blame attribution.
4. **Composable Creative & World Primitives:** `.bclip` + 6-DoF IK + `.bsdf` corridors, live F4/F9 HUD & Pose Composer, `QuestGraph` & `WorldChronicle`, 3D audio/lip-sync, and **C-ABI v0.11** + Lua 5.4 `host.*`.

## 4-Layer Architecture (15 Acyclic Crates)
The layers group crates by **responsibility**, not by dependency order. The real dependency tiers are `TIERS` in [`crates/backlot-cli/tests/workspace_layers.rs`](crates/backlot-cli/tests/workspace_layers.rs) (a crate may depend only on strictly lower tiers): **T0** `plugin-abi`, `menu`, `bridge`, `scan`, `loader` · **T1** `vfs`, `audio`, `sdk`, `menu-asi` · **T2** `native`, `stage` (siblings: never depend on each other) · **T3** `cast` · **T4** `runtime` · **T5** `asi`, `cli`.
- **Layer 0:** `backlot-loader`, `backlot-scan`, `backlot-native` (detours, `scrNativeCallContext`, `crSkeleton`/`crFrame` hooks, DX12/Vulkan overlay).
- **Layer 1:** `backlot-bridge`, `backlot-vfs`, `backlot-audio`, `backlot-runtime` (`WorldSnapshot`, `BacklotFiDevice`, 3D audio, `RuntimeHost`, cosaves, IPC).
- **Layer 2:** `backlot-plugin-abi` (zero-dep `#[repr(C)]`, `ABI_MAJOR=0`, `ABI_MINOR=11`), `backlot-sdk` (sandboxed Lua 5.4 `host.*`, strict `docs_parity`).
- **Layer 3:** `backlot-stage`, `backlot-cast`, `backlot-menu` (`serde`-only standalone), `backlot-menu-asi` (`BacklotMenu.asi`).
- **Entrypoints & CLI:** `backlot-asi` (`Backlot.asi`), `backlot-cli` (`audit`, `calibrate-mesh`, `import-motion`, `physics-test`, `conformance`, `package`, `studio`, `live smoke`, `live screenshot`, `live cycle` — the unattended wrapper, not yet run against the game).

## Non-Negotiable Rules
- **Native-First Rendering (`VS2`/`VS3`):** Post-Present DX12 3D custom-mesh rendering is `DebugCutawayOnly`; shipping deformation (`backlot_tier2_deform.hlsl` + `CSMainVelocity`) and wardrobe layering belong in RAGE's G-buffer and `fiDevice` VFS.
- **100% Native Vanilla Compatibility (`T1A`–`T2B`):** Interaction-mesh retargeting, Havok affordances, contact-preserving transitions, procedural life, strain micro-materials, direct touch, and XPBD tethers must work on native vanilla ped meshes as well as custom bodies.
- **Platform Primitives Over Hardcoding (`VS4`):** Keep physics/law/event/environment capabilities composable primitives in SDK/Lua (`Observe & Layer, Never Hijack`).
- **Real-Time & Safety Invariants:** Zero heap allocation or blocking locks on script-fiber hot paths; fail-closed three-state Online/anti-cheat gate (`Unknown` → `Confirmed` after `30` clean probes → latched `Tripped`; a trip issues no native calls); SEH/VEH `try_read_mem`; owner-scoped RAII teardown on hot-reload/unload.
- **C-ABI & Docs Parity:** Any Lua `host.*` addition MUST match 1:1 across [`crates/backlot-sdk/src/lua_sandbox.rs`](crates/backlot-sdk/src/lua_sandbox.rs), [`types/backlot.lua`](types/backlot.lua), [`docs/lua-api-reference.md`](docs/lua-api-reference.md), and [`docs/llms-full.txt`](docs/llms-full.txt) (enforced by `docs_parity` test).
- **Blender & Custom Body Contract:** Follow [`AGENTS.md`](AGENTS.md) Sections 7–8 (CC0 `v1.4.1` base meshes, 3-island harmonic arm repose + DQS, zero-morph rest, 15 `MORPH_CHANNELS`, `>= 20 mm` rest / `>= 10 mm` dilated rectovaginal septum, ray-cast mouth bag, offscreen OpenGL PNG QA). The septum minimums are `SEPTUM_MIN_REST_MM` / `SEPTUM_MIN_DILATED_MM` in [`tools/blender/backlot_body_kit.py`](tools/blender/backlot_body_kit.py): authored constants with no recorded derivation. A body whose septum cannot be measured fails the build.

## Current Status Snapshot (`main`)
Three labels only, defined in [`docs/ROADMAP.md` — Status Labels](docs/ROADMAP.md#status-labels). Label from code, not prose; when unsure pick the weaker one. **No row is labelled live-verified.** The only in-game record is a written note from one manual session on 2026-12-06 ([`docs/audits/`](docs/audits/2026-12-06-animation-and-contact-audit.md#seen-in-the-game-on-2026-12-06)); no log or screenshot is committed, so no label changed.
- **wired-but-unverified** (a code path into the game exists): `#19` `VS1` pose/IK/ground-probe path, `#23` `T1A`, `#24` `T1B`, `#26` `T2B` Direct Touch & XPBD tether pose, `#27` `T3` Pose Composer, `#6` (F4 `"Inspector & Logs"` + F9 `"LIVE INSPECTOR & LOGS"` strip), `#7` (prompt owner routing, `OnL2Prompt` visibility, `"More..."` pagination), `#11` (`backlot-cli live smoke`, `live screenshot`, and `live cycle`, which has run against fakes only).
- **offline-only** (mocks only, or the live backend forwards to a stub): `#20` `VS2` (no G-buffer hook), `#21` `VS3` (no `fiDevice` hook; only three garment actions call natives), `#22` `VS4` (most ops end in the stub), `#25` `T2A`, `T2B` Euphoria/cloth/rope, `T3` `import-motion` and packaging, cast sidecar save/load, `#8` reputation. See [Known Gaps](docs/ROADMAP.md#known-gaps).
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
