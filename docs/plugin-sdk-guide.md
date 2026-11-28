# Backlot Plugin SDK Guide

Backlot (`backlot-sdk`) provides a versioned C-ABI (`include/plugin_sdk.h`) for native plugins (**C++17**, **Rust `cdylib`**, and **C# NativeAOT**) alongside a hardened **Lua 5.4** (`mlua`) sandbox for event-driven gameplay scripting, declarative UI/HUD registration, and automatic `/plugins` directory loading.

---

## 1. Versioned C-ABI Overview (`include/plugin_sdk.h`)

The C-ABI contract in `include/plugin_sdk.h` and `crates/backlot-sdk/src/abi.rs` is **v0.2** (`GTA_SCENE_ABI_MAJOR = 0`, `GTA_SCENE_ABI_MINOR = 2`; `ABI_MAJOR = 0`, `ABI_MINOR = 2`).

### Required Plugin Exports

Every native dynamic library (`.dll` on Windows, `.dylib` on macOS, `.so` on Linux) must export two `extern "C"` entry points:

```c
GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size);
GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host);
```

> **FFI unwind rule:** Native C-ABI exports must never unwind across `extern "C"`. Starter templates enforce this by wrapping exports in `std::panic::catch_unwind` (Rust) and `try { ... } catch (...)` (C++17), returning `GTA_SDK_INTERNAL_ERROR` (`6`) on failure.

1. **Two-way ABI negotiation (`plugin_query_info`):**
   - Validates `out_info != NULL` (returns `GTA_SDK_INVALID_HANDLE` = `1`) and `out_size >= sizeof(GtaPluginInfo)` (returns `GTA_SDK_BUFFER_TOO_SMALL` = `2`).
   - Populates `GtaPluginInfo`:
     - `abi_major` (`uint16_t`), `abi_minor` (`uint16_t`), `struct_size` (`uint32_t`)
     - `plugin_id_hash` (`uint64_t` — non-zero identifier hash)
     - `name_utf8` (`const uint8_t*`) and `name_len` (`size_t`)
   - The host (`validate_plugin_abi`) rejects `abi_major != ABI_MAJOR`, `abi_minor > ABI_MINOR`, `struct_size < MIN_PLUGIN_INFO_SIZE_V0_1`, or `plugin_id_hash == 0` with `SdkStatus::AbiMismatch` (`3`) or `SdkStatus::InvalidHandle` (`1`).

2. **Host vtable & backward compatibility (`plugin_init`):**
   - Receives `const GtaHostApiVTable* host` (`HostApiVTable` in Rust, where all vtable function pointers are typed as `unsafe extern "C" fn`).
   - Plugins must check `host->abi_major == GTA_SCENE_ABI_MAJOR` and `host->struct_size >= sizeof(GtaHostApiVTable)` (returning `GTA_SDK_ABI_MISMATCH` = `3` on mismatch).
   - Trailing function pointers in `GtaHostApiVTable` (`register_prompt`, `register_radial_entry`, `set_hud_meter`) were appended at the end of the vtable in v0.2 while keeping `abi_major = 0` and checking `abi_minor <= ABI_MINOR`, so existing compiled v0.1 plugins remain binary-compatible.

### Host API Functions (`GtaHostApiVTable` v0.2)

> **ABI v0.2 scope:** `HostApiVTable` v0.2 supports string interning (`intern_str`) and declarative UI registration (`register_prompt`, `register_radial_entry`, `set_hud_meter`) during `plugin_init`. Runtime native hook registration and live meter/abort host bindings (`get_core_meter`, `queue_abort_scene`) are planned for the next ABI revision.

| Field | Signature (C / Rust `unsafe extern "C" fn`) | Purpose |
| :--- | :--- | :--- |
| `host_ctx` | `void*` | Opaque host state pointer passed as the first argument to every vtable call. |
| `intern_str` | `uint64_t (*)(void* ctx, const uint8_t* ptr, size_t len)` | Computes the canonical 64-bit `InternedId` (`hash_canonical_str`) for meter, tag, or scene keys (returns `0` on invalid UTF-8 / null / oversized string > 64 KiB). |
| `get_core_meter` | `uint32_t (*)(void* ctx, uint64_t actor_handle, uint32_t meter_id, float* out_val)` | Reserved for querying a normalized core meter (`0.0..=1.0`) for an opaque 64-bit generational `actor_handle` (live binding planned for the next ABI revision). |
| `queue_abort_scene` | `uint32_t (*)(void* ctx, uint64_t scene_handle)` | Reserved for requesting deferred termination of an active scene instance (live binding planned for the next ABI revision). |
| `free_bytes` | `void (*)(void* ctx, uint8_t* ptr, size_t len, size_t align)` | Host allocator release callback for host-allocated byte buffers. |
| `register_prompt` | `uint32_t (*)(void* ctx, const GtaPromptDesc* desc)` | Registers or updates a declarative interaction prompt in `UiRegistry` during `plugin_init` (v0.2). |
| `register_radial_entry` | `uint32_t (*)(void* ctx, const GtaRadialEntryDesc* desc)` | Registers or updates a declarative radial wheel entry in `UiRegistry` during `plugin_init` (v0.2). |
| `set_hud_meter` | `uint32_t (*)(void* ctx, const GtaHudMeterDesc* desc)` | Registers or updates a normalized HUD meter (`0.0..=1.0`) in `UiRegistry` during `plugin_init` (v0.2). |

### Fixed-Width Status Codes (`GtaSdkStatus` / `SdkStatus`)

All FFI calls return `uint32_t` (`#[repr(u32)]`) rather than bare C enums:

| Constant (C) | Variant (Rust) | Value |
| :--- | :--- | :--- |
| `GTA_SDK_OK` | `SdkStatus::Ok` | `0` |
| `GTA_SDK_INVALID_HANDLE` | `SdkStatus::InvalidHandle` | `1` |
| `GTA_SDK_BUFFER_TOO_SMALL` | `SdkStatus::BufferTooSmall` | `2` |
| `GTA_SDK_ABI_MISMATCH` | `SdkStatus::AbiMismatch` | `3` |
| `GTA_SDK_REENTRANCY_DENIED` | `SdkStatus::ReentrancyDenied` | `4` |
| `GTA_SDK_BUDGET_EXCEEDED` | `SdkStatus::BudgetExceeded` | `5` |
| `GTA_SDK_INTERNAL_ERROR` | `SdkStatus::InternalError` | `6` |

### Opaque Generational Handles

Entity handles are packed into 64-bit integers (`(gen << 32) | raw`) via `pack_opaque_handle(raw, gen)` and decoded via `unpack_opaque_handle(handle)` in `crates/backlot-sdk/src/abi.rs`. Never dereference handles as raw pointers.

---

## 2. Priority Hook Chains, Panic Isolation & Deferred Actions

`HookDispatcher` (`crates/backlot-sdk/src/hooks.rs`) dispatches `GtaHookEvent` / `HookEvent` payloads across five hook kinds (`GtaHookKind` / `HookKind`). Across the C-ABI, `HookEvent::kind` is stored as a raw `u32` (never a bare Rust enum); construct events in Rust via `HookEvent::new(HookKind::..., tick, scene_handle, actor_handle, param_hash)` and decode safely via `HookEvent::hook_kind() -> Option<HookKind>` (invalid discriminants are rejected with `SdkStatus::InvalidHandle`):

| Enum Value | C Constant | Rust Variant | Lua Callback |
| :--- | :--- | :--- | :--- |
| `0` | `GTA_HOOK_ON_SCENE_START` | `HookKind::OnSceneStart` | `on_scene_start(ev)` |
| `1` | `GTA_HOOK_ON_SCENE_END` | `HookKind::OnSceneEnd` | `on_scene_end(ev)` |
| `2` | `GTA_HOOK_ON_INPUT_OVERRIDE` | `HookKind::OnInputOverride` | `on_input_override(ev)` |
| `3` | `GTA_HOOK_ON_TICK_1HZ` | `HookKind::OnTick1Hz` | `on_tick_1hz(ev)` |
| `4` | `GTA_HOOK_ON_L2_PROMPT` | `HookKind::OnL2Prompt` | `on_l2_prompt(ev)` |

### `PassThrough` vs. `Handled`

- Hooks are sorted by **descending `priority`** (`i32`), tie-broken deterministically by **ascending `plugin_id_hash`**.
- Return **`GTA_HOOK_PASS_THROUGH` (`0`)** (`HookResult::PassThrough` / Lua `"pass_through"`) for additive behavior (e.g., UI registration, logging, metrics) so lower-priority plugins continue executing.
- Return **`GTA_HOOK_HANDLED` (`1`)** (`HookResult::Handled` / Lua `"handled"`) to claim the event and stop propagation down the chain (e.g., overriding standard melee input).

### Panic Circuit Breaker & Re-Entrancy Protection

- Every host vtable trampoline (`loader.rs`) and host-dispatched hook closure (`HookDispatcher::dispatch`, including Lua callbacks) runs inside `std::panic::catch_unwind` (with `panic = "unwind"` in `Cargo.toml`). Native C-ABI exports must not unwind across `extern "C"` (the C++17 and Rust templates wrap exports in `try/catch` and `catch_unwind`).
- If a callback panics or returns an `Err(SdkStatus)`, `consecutive_errors` increments. Reaching `max_consecutive_errors` (default `3` in `HookDispatcher::default()`) disables that plugin for that hook chain (`is_plugin_disabled` returns `true`) while the rest of the runtime keeps ticking.
- Nested re-entrant dispatch is blocked with `SdkStatus::ReentrancyDenied` (`4`).

### Deferred Mutation Queue (`HookDispatchContext`)

Plugins never mutate `SceneRunner` state inline during a hook chain. Instead, `HookDispatchContext` stages mutations (`DeferredPluginAction::AbortScene`, `DeferredPluginAction::TriggerScene`) via `queue_abort_scene(scene_id)` and `queue_trigger_scene(scene_hash, actor_handle)`. `RuntimeHost::dispatch_hook` drains and applies these actions only after the hook chain finishes. Invalid or stale `scene_id` handles are rejected immediately with `SdkStatus::InvalidHandle`.

---

## 3. Declarative UI, Prompts, Radial Entries & HUD SDK

To keep third-party plugins decoupled from DirectX / ImGui / Scaleform rendering, `backlot-sdk` provides a bounded, deterministic `UiRegistry` (`crates/backlot-sdk/src/ui.rs`):

- **Capacity & Label Bounds:** `MAX_PROMPTS = 64`, `MAX_RADIAL_ENTRIES = 64`, `MAX_HUD_METERS = 32`, `MAX_UI_LABEL_LEN = 128` bytes. Exceeding capacities returns `SdkStatus::BudgetExceeded` (`5`); labels longer than 128 bytes return `SdkStatus::BufferTooSmall` (`2`); empty labels or zero `id_hash` return `SdkStatus::InvalidHandle` (`1`).
- **Deterministic Ordering:** `prompts()` and `radial_entries()` sort by descending `priority`, then ascending `id_hash`; `hud_meters()` sorts by ascending `id_hash`. Upserting an existing `id_hash` updates the entry in place.

### C / C++ / Rust / C# Native Descriptors (`include/plugin_sdk.h`)

In `HostApiVTable` v0.2, native plugins invoke these functions during `plugin_init` (runtime native hook callbacks and live meter/abort host bindings are planned for the next ABI revision):

- **`register_prompt(host_ctx, &GtaPromptDesc)`** (`PromptDesc` in Rust):
  - Fields: `id_hash`, `scene_hash`, `label_utf8` / `label_len`, `input_hint_utf8` / `input_hint_len`, `priority`, `_pad`.
- **`register_radial_entry(host_ctx, &GtaRadialEntryDesc)`** (`RadialEntryDesc` in Rust):
  - Fields: `id_hash`, `category_hash`, `action_hash`, `label_utf8` / `label_len`, `priority`, `_pad`.
- **`set_hud_meter(host_ctx, &GtaHudMeterDesc)`** (`HudMeterDesc` in Rust):
  - Fields: `id_hash`, `meter_key_hash`, `label_utf8` / `label_len`, `value_norm` (finite values clamped to `0.0..=1.0`, non-finite coerced to `0.0`), `visible` (`0` or non-zero).

### Lua 5.4 Declarative UI API (`host.*`)

- `host.register_prompt(id_str, scene_id_str, label, input_hint, priority)` *(where `input_hint` is optional/`nil`)*
- `host.register_radial(id_str, category_str, action_str, label, priority)`
- `host.set_hud_meter(id_str, meter_key_str, label, value_norm, visible)`

Lua UI calls are staged per script load or callback (`staged_prompts`, `staged_radial`, `staged_meters`) and committed into `committed_ui` (`commit_staged_ui`) only when the chunk or hook finishes cleanly without error or budget exhaustion. Hosts drain dynamic UI updates committed during Lua callbacks via `LoadedPluginSet::drain_lua_ui_into(&mut target)`.

---

## 4. Hardened Lua 5.4 Sandbox (`LuaPluginSandbox`)

`LuaPluginSandbox` (`crates/backlot-sdk/src/lua_sandbox.rs`) runs vendored **Lua 5.4** via `mlua` with only `StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH` loaded and strict isolation:

- **Stripped Globals, Finalizers & DoS Vectors:**
  - `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`, `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, and `warn` are all set to `nil`, along with `string.find`, `string.match`, `string.gmatch`, and `string.gsub`. Text-only chunks are enforced (`ChunkMode::Text`).
  - `setmetatable` is wrapped to reject tables defining `__gc` or `__close` metamethods.
- **64-Bit Hash Preservation & Key Caps:** `host.intern(str)` losslessly bitcasts the 64-bit `u64` hash (`hash_canonical_str`) into a signed Lua 5.4 64-bit integer (`i64`) so high-bit hashes match `ev.param_hash` without float53 precision loss. `host.intern` and all Lua UI string keys (`id_str`, `scene_id_str`, `category_str`, `action_str`, `meter_key_str`) are capped at `MAX_INTERN_KEY_LEN` (`1024` bytes).
- **Automatic Tick Epoch Enforcement:** Hook callbacks receive an epoch-enforced `HookEventView` userdata; reading any field (`ev.tick`, `ev.scene_handle`, `ev.actor_handle`, `ev.param_hash`) outside the active tick epoch automatically raises a Lua runtime error. Scripts may also call `host.verify_view_epoch(ev.tick)` explicitly to assert the active tick epoch.
- **Instruction & Memory Budgets:**
  - `set_memory_limit` caps heap allocation using the unified `4 MiB` default (`DEFAULT_LUA_MEMORY_BYTES`) across `load_plugins_from_dir`, `backlot-cli abi-check`, and `backlot-cli conformance`.
  - A persistent `LUA_MASKCOUNT` hook stays installed for the entire lifetime of the VM (including `Drop` / `lua_close`, with a `1,000`-instruction drop guard), checking execution every `1,000` instructions against `instruction_budget` (`DEFAULT_LUA_INSTRUCTION_BUDGET` = `50,000`; minimum floor `1,000`) and returning `SdkStatus::BudgetExceeded` (`5`) on runaway loops.
- **Staged Rollback on Failure:** If a Lua callback errors or exceeds its instruction/memory budget, `active_tick` resets to `u64::MAX` and all staged aborts (`MAX_STAGED_ABORTS = 64`) and staged UI registrations from that invocation are cleared rather than committed.

### Starter Lua 5.4 Example (`templates/sample-plugin-lua/plugin.lua`)

```lua
local METER_KEY = host.intern("needs:composure")

function on_scene_start(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end

function on_input_override(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == METER_KEY then
        return "handled"
    end
    return "pass_through"
end

function on_tick_1hz(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end
```

---

## 5. Automatic `/plugins` Loading & Fault Isolation (`plugin_dir.rs`)

`crates/backlot-sdk/src/plugin_dir.rs` provides automatic, fault-isolated discovery and loading for `/plugins` directories:

- `discover_plugin_paths(dir)` scans `dir` and immediate subdirectories (`depth <= 1`) deterministically for `.lua` scripts and platform native plugin binaries (`.dll` on Windows, `.dylib` on macOS, `.so` on Linux). Missing directories return `Ok(vec![])`.
- `load_plugins_from_dir(dir, &mut dispatcher)` bounds `.lua` script file sizes to `MAX_LUA_SCRIPT_BYTES` (`2 MiB`) before loading, registers each Lua plugin into `HookDispatcher` (across all 5 `HookKind` slots at priority `0`), and verifies/initializes each native C-ABI plugin via `load_native_plugin_retained`.
- **Lifetime retention & dynamic Lua UI:** `LoadedPluginSet` retains loaded native plugin libraries (`native_plugins: Vec<LoadedNativePlugin>`) and Lua sandboxes for the lifetime of the set, merges initial declarative UI entries into `LoadedPluginSet.ui`, and provides `drain_lua_ui_into(&self, target: &mut UiRegistry)` to merge dynamic UI updates emitted during Lua hook callbacks.
- **Fault isolation:** Any script or native binary that exceeds size limits or fails ABI negotiation, initialization, or Lua sandbox loading is recorded in `LoadedPluginSet.failures` without preventing healthy sibling plugins from loading.
- **v0.2 native boundary:** In ABI v0.2, native plugins loaded from `/plugins` perform string interning and declarative UI registration during `plugin_init`; runtime native hook registration and live meter/abort host bindings are planned for the next ABI revision.

---

## 6. Starter Templates & Building Native Plugins

All four starter templates live under `templates/`:

- **C++17 (`templates/sample-plugin-cpp/plugin.cpp`):**
  ```bash
  # macOS
  clang++ -std=c++17 -shared -fPIC -I include templates/sample-plugin-cpp/plugin.cpp -o /tmp/sample_cpp_plugin.dylib
  # Windows (MSVC Developer Command Prompt)
  cl /nologo /LD /std:c++17 /Iinclude templates\sample-plugin-cpp\plugin.cpp /Fe:sample_cpp_plugin.dll
  ```
- **Rust (`templates/sample-plugin-rust/src/lib.rs`):**
  ```bash
  cargo build --manifest-path templates/sample-plugin-rust/Cargo.toml --offline
  ```
- **C# .NET 8 NativeAOT (`templates/sample-plugin-csharp/SamplePlugin.cs`):**
  Uses `[StructLayout(LayoutKind.Sequential)]` structs (`GtaPluginInfo`, `GtaHostApiVTable`) and `[UnmanagedCallersOnly(EntryPoint = "...", CallConvs = new[] { typeof(CallConvCdecl) })]` exports compiled with `PublishAot=true`.
- **Lua 5.4 (`templates/sample-plugin-lua/plugin.lua`):**
  Loaded directly as UTF-8 text by `LuaPluginSandbox`.

---

## 7. Verifying Plugins with `backlot-cli`

Use `abi-check` and `conformance` before distributing any plugin:

```bash
# Host ABI layout check + verify a Lua or native (.dylib/.dll/.so) plugin loads & inits cleanly
cargo run --offline -p backlot-cli -- abi-check /tmp/sample_cpp_plugin.dylib --format json
cargo run --offline -p backlot-cli -- abi-check templates/sample-plugin-lua/plugin.lua --format json

# Full conformance suite (ABI major-mismatch rejection, priority chaining, stale-handle
# rejection, panic circuit breaker, Lua sandbox hardening + budget trap, and user plugin verification)
cargo run --offline -p backlot-cli -- conformance /tmp/sample_cpp_plugin.dylib --format json
cargo run --offline -p backlot-cli -- conformance templates/sample-plugin-rust/target/debug/libsample_plugin_rust.dylib --format json
cargo run --offline -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json
```

### Diagnostic Codes (`abi-check` & `conformance`)

- `I0600` / `E0600`: Host C-ABI self-check (`PluginInfo`, `HookEvent`, `HostApiVTable` sizes).
- `I0601` / `E0601`: Lua 5.4 sandbox load check.
- `I0602` / `E0602`: Native binary load, `plugin_query_info`, ABI check, and `plugin_init` via `load_and_verify_native_plugin`.
- `I0610`–`I0614` / `E0610`–`E0614`: Conformance checks for ABI mismatch rejection (`0610`), priority hook chain + stale handle + circuit breaker (`0611`), Lua sandbox hardening (`coroutine` stripped, `__gc` rejected) + instruction budget trap (`0612`), user Lua callbacks (`0613`), and user native C-ABI handshake/init (`0614`).
