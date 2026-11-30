# Backlot C / C++ / C# SDK Headers (`C-ABI v0.8`)

| File | Language | Target |
| :--- | :--- | :--- |
| `plugin_sdk.h` | C / C++ | Canonical C-ABI `v0.8` (`GtaPluginInfo`, `GtaHostApiVTable`, 19 `GtaHookKind`s including `OnTickSim`, `OnFrame`, `OnGarmentStateChanged` & `OnApproachFailed`, `GtaHotkeyDesc`). |
| `backlot_sdk.hpp` | C++17 | Header-only ergonomic wrapper (`backlot::HostApi`, `backlot::fnv1a_64`, `backlot::event_delta_sec`) over `plugin_sdk.h`. |
| `BacklotSdk.cs` | C# (.NET 8 NativeAOT) | Unmanaged `GtaHostApiVTable` v0.8 bindings, `HookOn*` constants & `BacklotAbi.Fnv1a64`. |
| `backlot_menu.h` | C / C++ | Standalone `BacklotMenu.asi` C-ABI `v0.1` (`backlot_menu_register_*`, `backlot_menu_{get,set}_{toggle,slider,choice}`, `backlot_menu_drain_action`). |

## ABI & Safety Rules

- Always check `host->abi_major == GTA_SCENE_ABI_MAJOR` and `host->struct_size >= sizeof(GtaHostApiVTable)` in `plugin_init`.
- Never unwind C++ exceptions or Rust panics across `extern "C"` boundaries.
- Never dereference opaque `uint64_t` actor or scene handles as pointers.
