# Backlot Workspace Crates (Acyclic DAG)

Backlot is organized as a 12-crate acyclic Rust workspace with `unsafe_code = "deny"` at the workspace root (`unsafe` is isolated strictly to FFI/Win32 boundaries) and `panic = "unwind"` for FFI panic containment.

```mermaid
flowchart TD
    ABI[backlot-plugin-abi] --> SDK[backlot-sdk]
    MENU[backlot-menu] --> SDK
    MENU --> MENUASI[backlot-menu-asi]
    MENU --> ASI[backlot-asi]
    BRIDGE[backlot-bridge] --> STAGE[backlot-stage]
    BRIDGE --> CAST[backlot-cast]
    BRIDGE --> NATIVE[backlot-native]
    BRIDGE --> SDK
    BRIDGE --> ASI
    BRIDGE --> CLI[backlot-cli]
    SCAN[backlot-scan] --> NATIVE
    SCAN --> ASI
    SCAN --> CLI
    STAGE --> CAST
    STAGE --> ASI
    STAGE --> CLI
    CAST --> ASI
    CAST --> CLI
    NATIVE --> ASI
    SDK --> ASI
    SDK --> CLI
    LOADER[backlot-loader]
```

| Crate | Role | Key Features / Notes |
| :--- | :--- | :--- |
| `backlot-plugin-abi` | Pure `#[repr(C)]` C-ABI `v0.11` contract | Zero external dependencies |
| `backlot-menu` | `MenuHost`, `HotkeyRegistry`, `InputArbiter`, `NativeDatabindingMenuBackend`, `CreatorOverlayState` | `serde`-only |
| `backlot-menu-asi` | Standalone `BacklotMenu.asi` (`cdylib`) | Exports `include/backlot_menu.h` (`get`/`set` items + `drain_action`) |
| `backlot-loader` | Proxy DLL loader (`version.dll` / `dinput8.dll`) | Fail-closed single-player gate |
| `backlot-bridge` | `WorldSnapshot`, `VehicleSnapshot`, `GameBridge`, IPC | `mock` feature for headless testing |
| `backlot-scan` | PE32+/RTTI/AoB scanner, `iced-x86` `auto-sig`, 10-domain `dump-anchors`, `diff_struct_snapshots`, `AddressLib` (`BLAL`), `NativeCrossmap` (`BLCM`) | Offline & live memory safe readers |
| `backlot-native` | `Rage9Bridge`, `GameTargetProfile` (`gta6_default` + dev `rdr2_testbed`), `iced-x86` relocatable detours + W^X trampolines, `ScrNativeCallContext`, `BoneIdMap`, RAGE↔Backlot `basis`, `EventInterceptionPipeline`, `RuntimeSnifferLog`, dumpers | GTA VI (`rage9`) primary + isolated dev `rdr2_testbed` (zero RDR2 assumptions in core crates) |
| `backlot-stage` | `manifest.toml`, `.bclip`, `.bsdf`, `SceneRunner`, inertialization, Multi-Chain 6-DoF IK, `[garment_states]`, `[[distributions]]`, `[[anim_layers]]`, `audit`, leases & consequences | Deterministic, zero-unsafe |
| `backlot-cast` | 1Hz `ActorSim`, 3-tier VIP identity, `GameClockTimer`, `WorldChronicle`, custom meters, status tags, `GTASIM1` sidecars | Off-thread simulation |
| `backlot-sdk` | C-ABI `v0.11` loader (`36` vtable functions, `27` hooks), hardened Lua 5.4 sandbox (`93` `host.*` APIs), latency profiler, `menu.toml`, `UiRegistry` | Circuit breaker & epoch guard |
| `backlot-asi` | Production `.asi` `RuntimeHost`, lock-free VEH ring, Studio IPC (`:7879`) + struct-diff probe + domain dumps, auto-saved `menu_settings.json`, Windows `DllMain` | `default = ["menu"]` |
| `backlot-cli` | Developer & creator CLI (`18` subcommands + Live Studio `:7878`) | `--format json` on all commands |
