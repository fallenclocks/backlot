# Backlot Workspace Crates (Acyclic DAG)

Backlot is organized as a 16-crate acyclic Rust workspace with `unsafe_code = "deny"` at the workspace root (`unsafe` is isolated strictly to FFI/Win32 boundaries) and `panic = "unwind"` for FFI panic containment.

## Dependency Tiers

The dependency order is pinned by `TIERS` in [`backlot-cli/tests/workspace_layers.rs`](backlot-cli/tests/workspace_layers.rs). A crate may depend only on crates in strictly lower tiers (dev-dependencies included), so crates inside one tier never depend on each other. If the graph legitimately changes, update `TIERS` in the same change.

| Tier | Crates |
| :---: | :--- |
| **T0** | `backlot-plugin-abi`, `backlot-menu`, `backlot-bridge`, `backlot-scan`, `backlot-loader` |
| **T1** | `backlot-vfs`, `backlot-audio`, `backlot-sdk`, `backlot-menu-asi` |
| **T2** | `backlot-native`, `backlot-stage` |
| **T3** | `backlot-cast`, `backlot-asi` |
| **T4** | `backlot-runtime` |
| **T5** | `backlot-core`, `backlot-cli` |

- `backlot-native` and `backlot-stage` are siblings in T2 and must never depend on each other, in either direction. `backlot-runtime` is the lowest crate that uses both.
- The same test pins two external-dependency allowlists: `backlot-plugin-abi` may have no external dependency, and `backlot-menu` may have only `serde`.
- The "4-layer architecture" in [`AGENTS.md`](../AGENTS.md) and [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/) groups the same crates by responsibility. It is not the dependency order; the "Layer" column below gives that grouping.

Direct workspace dependencies (from each crate's `Cargo.toml`):

```mermaid
flowchart TD
    ABI[backlot-plugin-abi] --> SDK[backlot-sdk]
    MENU[backlot-menu] --> SDK
    MENU --> MENUASI[backlot-menu-asi]
    MENU --> RUNTIME[backlot-runtime]
    BRIDGE[backlot-bridge] --> VFS[backlot-vfs]
    BRIDGE --> AUDIO[backlot-audio]
    BRIDGE --> SDK
    BRIDGE --> NATIVE[backlot-native]
    BRIDGE --> STAGE[backlot-stage]
    BRIDGE --> CAST[backlot-cast]
    BRIDGE --> RUNTIME
    BRIDGE --> ASI[backlot-asi]
    BRIDGE --> CORE[backlot-core]
    BRIDGE --> CLI[backlot-cli]
    SCAN[backlot-scan] --> NATIVE
    SCAN --> RUNTIME
    SCAN --> CLI
    VFS --> NATIVE
    VFS --> STAGE
    VFS --> RUNTIME
    AUDIO --> STAGE
    AUDIO --> RUNTIME
    AUDIO --> CLI
    SDK --> RUNTIME
    SDK --> CLI
    ABI --> CLI
    NATIVE --> RUNTIME
    NATIVE --> ASI
    NATIVE --> CORE
    NATIVE --> CLI
    STAGE --> CAST
    STAGE --> RUNTIME
    STAGE --> CLI
    CAST --> RUNTIME
    CAST --> CLI
    RUNTIME --> CORE
    RUNTIME --> CLI
    MENUASI[backlot-menu-asi] --> CORE
    LOADER[backlot-loader]
```

## Crates

Statuses for what each crate does in the running game are in [Roadmap — Status Labels](https://backlot-docs.clocks.workers.dev/contributing/roadmap/#status-labels). No feature is labelled live-verified yet; an unattended `live cycle` pass on `RDR2.exe` is archived in [`docs-internal/evidence/2026-12-06-rdr2-live-cycle/`](../docs-internal/evidence/2026-12-06-rdr2-live-cycle/README.md).

| Crate | Tier | Layer | Role | Notes |
| :--- | :---: | :---: | :--- | :--- |
| `backlot-plugin-abi` | T0 | 2 | Pure `#[repr(C)]` C-ABI `v0.12` contract (`39` vtable functions, `27` hook kinds) | Zero external dependencies |
| `backlot-menu` | T0 | 3 | `MenuHost`, `HotkeyRegistry`, `InputArbiter`, `NativeDatabindingMenuBackend`, `CreatorOverlayState` | `serde`-only |
| `backlot-bridge` | T0 | 1 | Engine-agnostic contracts: `WorldSnapshot`, `VehicleSnapshot`, typed domain commands, `GameBridge`, capability table, `SafetyGate`, Studio IPC protocol, `EventInterceptionPipeline` | `mock` feature (`MockBridge`) for headless testing |
| `backlot-scan` | T0 | 0 | PE32+/RTTI/AoB scanner, `iced-x86` `auto-sig`, 10-domain `dump-anchors`, `diff_struct_snapshots`, `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`) | Offline PE dumps and live memory readers |
| `backlot-loader` | T0 | 0 | Proxy DLL loader (`version.dll` / `dinput8.dll`) | `cdylib`. Its gate is a module and launch-flag blocklist; proving single-player is the job of the `SafetyGate` in the `.asi` |
| `backlot-vfs` | T1 | 1 | Virtual mount tables, `BacklotFiDevice`, load-time `.meta`/`.ymt` delta patching, `PoolAdjustmentPlan` | Offline-only: no `fiDevice` hook installs it into the game yet |
| `backlot-audio` | T1 | 1 | Off-thread 3D stereo mixer, WASAPI output sink, virtual radio, audio overrides, viseme lip-sync | |
| `backlot-sdk` | T1 | 2 | C-ABI `v0.12` plugin loader, hardened Lua 5.4 sandbox (`93` `host.*` APIs), `RpcRegistry`, latency profiler, `menu.toml`, `UiRegistry` | Circuit breaker & epoch guard; `docs_parity` test |
| `backlot-menu-asi` | T1 | 3 | Standalone `BacklotMenu.asi` exporting `include/backlot_menu.h` | `cdylib`. Exports the C menu API only; it installs no render or input hook |
| `backlot-native` | T2 | 0 | `Rage9Bridge`, `Win32Rage9Ops` (ScriptHookRDR2 / DirectRage / stub fallback), `GameTargetProfile` (`gta6_default` + dev `rdr2_testbed`), `iced-x86` detours, `ScrNativeCallContext`, `crSkeleton` pose hook, DX12/Vulkan overlay, Tier 2 deform types, `rdr2_natives` | Must not depend on `backlot-stage` |
| `backlot-stage` | T2 | 3 | `manifest.toml`, `.bclip`, `.bsdf`, `SceneRunner`, inertialization, Multi-Chain 6-DoF IK, soft-tissue and contact solvers, body meshes, `[garment_states]`, `[[distributions]]`, `[[anim_layers]]`, `audit`, leases & consequences | Deterministic; must not depend on `backlot-native`. `mock` feature |
| `backlot-cast` | T3 | 3 | 1Hz `ActorSim`, 3-tier VIP identity, `GameClockTimer`, `WorldChronicle`, `QuestGraph`, custom meters, status tags, `GTASIM1` sidecars | Off-thread simulation |
| `backlot-runtime` | T4 | 1 | Composition root: `RuntimeHost` tick loop, hook dispatch, `LiveBootstrapSession`, Studio IPC server (`:7879`), diagnostics and VEH crash handler, `menu_settings.json` | `default = ["menu"]` |
| `backlot-asi` | T3 | shim | Pinned Windows `Backlot.asi` permanent shim: `DllMain`, 13 forwarding trampolines, `SHIM_GATE_TRIPPED`, `BacklotCore.dll` versioned staging, `Ctrl+Shift+F11` / trigger reload, rollback | `cdylib`; `menu = []` (no-op feature kept for compatibility) |
| `backlot-core` | T5 | entry | Hot-reloadable `BacklotCore.dll` runtime: `LiveBootstrapSession`, `RuntimeHost`, skeleton hook arming, IPC server (`backlot_core_*` C ABI) | `cdylib`; `default = ["menu"]` |
| `backlot-cli` | T5 | entry | Developer & creator CLI (`33` subcommands incl. `live smoke` / `live screenshot` / `live reload-core` / `live cycle`, + Live Studio `:7878`) | `live cycle` 10/10 pass archived in `docs-internal/evidence/2026-12-06-rdr2-live-cycle/` |
