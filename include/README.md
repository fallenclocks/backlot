# Backlot C / C++ SDK Headers (`C-ABI v0.12`)

| File | Language | Target |
| :--- | :--- | :--- |
| `plugin_sdk.h` | C / C++ | Canonical C-ABI `v0.12` (`GtaPluginInfo`, `GtaHostApiVTable` with `39` functions, `27` `GtaHookKind`s including mutable event verdicts, sync RPC, `play_clip`, `GtaHotkeyDesc`, `GTA_CAPABILITY_*` ids, and companion body/micro-solve hooks). |
| `backlot_sdk.hpp` | C++17 | Header-only ergonomic wrapper (`backlot::HostApi` incl. `supports(capability_id)`, `backlot::fnv1a_64`, `backlot::event_delta_sec`) over `plugin_sdk.h`. |
| `backlot_menu.h` | C / C++ | Standalone `BacklotMenu.asi` C-ABI `v0.2` (`backlot_menu_register_*`, `backlot_menu_{get,set}_{toggle,slider,choice}`, `backlot_menu_drain_action`). |

*(Note: C# / .NET bindings are deferred until the live Windows runtime is verified in Phase 1; see [Universal Architecture](https://backlot-docs.clocks.workers.dev/contributing/architecture/).)*

## ABI & Safety Rules

- Always check `host->abi_major == GTA_SCENE_ABI_MAJOR` and `host->struct_size >= sizeof(GtaHostApiVTable)` in `plugin_init`.
- Never unwind C++ exceptions or Rust panics across `extern "C"` boundaries.
- Never dereference opaque `uint64_t` actor or scene handles as pointers.
