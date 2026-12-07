---
title: "Backlot Plugin SDK Guide"
description: "Versioned C-ABI v0.12 (39 vtable functions, 27 hooks), Lua 5.4 sandbox, menu.toml, RPC, and conformance guide."
---

Backlot (`backlot-sdk`) provides a versioned C-ABI (`include/plugin_sdk.h`) for native plugins (**C++17** and **Rust `cdylib`**) alongside a hardened **Lua 5.4** (`mlua`) sandbox for event-driven gameplay scripting, declarative UI/HUD registration, and automatic `/plugins` directory loading.

---

## 1. Versioned C-ABI Overview (`include/plugin_sdk.h` & `backlot-plugin-abi`)

The C-ABI contract in `include/plugin_sdk.h` and `crates/backlot-plugin-abi/src/lib.rs` (re-exported by `crates/backlot-sdk/src/abi.rs`) is **v0.12** (`GTA_SCENE_ABI_MAJOR = 0`, `GTA_SCENE_ABI_MINOR = 12`; `ABI_MAJOR = 0`, `ABI_MINOR = 12`), maintaining full backward compatibility with compiled `v0.1`–`v0.11` native plugins.

Ergonomic language wrappers are provided out of the box (C# / .NET bindings are deferred until post-Phase 2; see [`docs/ARCHITECTURE.md`](/contributing/architecture/)):
- **C++17:** `include/backlot_sdk.hpp` (`backlot::HostApi`)
- **Rust (`cdylib`):** `templates/sample-plugin-rust/src/backlot_wrapper.rs` (depends only on zero-dep `backlot-plugin-abi`)
- **Standalone Menu C-ABI (`BacklotMenu.asi`):** `include/backlot_menu.h` (`v0.2`)

### Required & Optional Plugin Exports

Every native dynamic library (`.dll` on Windows, `.dylib` on macOS, `.so` on Linux) must export two `extern "C"` entry points, plus an optional `plugin_shutdown` export:

```c
GTA_PLUGIN_EXPORT uint32_t plugin_query_info(GtaPluginInfo* out_info, size_t out_size);
GTA_PLUGIN_EXPORT uint32_t plugin_init(const GtaHostApiVTable* host);
GTA_PLUGIN_EXPORT void plugin_shutdown(void); /* optional (v0.3+) */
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

### Host API Functions (`GtaHostApiVTable` v0.12 — 39 Functions)

| Field | Signature (C / Rust `unsafe extern "C" fn`) | Purpose |
| :--- | :--- | :--- |
| `host_ctx` | `void*` | Opaque host state pointer passed as the first argument to every vtable call. |
| `intern_str` | `uint64_t (*)(void* ctx, const uint8_t* ptr, size_t len)` | Computes the canonical 64-bit `InternedId` (`hash_canonical_str`) for meter, tag, or scene keys (returns `0` on invalid UTF-8 / null / oversized string > 64 KiB). |
| `get_core_meter` | `uint32_t (*)(void* ctx, uint64_t actor_handle, uint32_t meter_id, float* out_val)` | Queries a normalized core meter (`0.0..=1.0`) for an opaque 64-bit generational `actor_handle`. |
| `queue_abort_scene` | `uint32_t (*)(void* ctx, uint64_t scene_handle)` | Requests deferred termination of an active scene instance. |
| `free_bytes` | `void (*)(void* ctx, uint8_t* ptr, size_t len, size_t align)` | Host allocator release callback for host-allocated byte buffers. |
| `register_prompt` | `uint32_t (*)(void* ctx, const GtaPromptDesc* desc)` | Registers or updates a declarative interaction prompt in `UiRegistry` (v0.2+). |
| `register_radial_entry` | `uint32_t (*)(void* ctx, const GtaRadialEntryDesc* desc)` | Registers or updates a declarative radial wheel entry in `UiRegistry` (v0.2+). |
| `set_hud_meter` | `uint32_t (*)(void* ctx, const GtaHudMeterDesc* desc)` | Registers or updates a normalized HUD meter (`0.0..=1.0`) in `UiRegistry` (v0.2+). |
| `register_hook` | `uint32_t (*)(void* ctx, uint32_t kind, int32_t priority, GtaNativeHookFn callback, void* user_ctx)` | Registers a native hook callback for any `GtaHookKind` (v0.3+). |
| `queue_trigger_scene` | `uint32_t (*)(void* ctx, const GtaTriggerSceneDesc* desc)` | Stages a deferred multi-actor scene trigger with optional `anchor_hash` (v0.3+). |
| `query_actor` | `uint32_t (*)(void* ctx, uint64_t actor_handle, GtaActorQuerySnapshot* out_actor)` | Queries a read-only `GtaActorQuerySnapshot` for `actor_handle` (v0.3+). |
| `get_custom_meter` | `uint32_t (*)(void* ctx, uint64_t actor_handle, uint64_t meter_key_hash, float* out_val)` | Queries a custom `backlot-cast` meter for `actor_handle` (v0.3+). |
| `get_world_tick` | `uint64_t (*)(void* ctx)` | Returns the current simulation world tick (v0.3+). |
| `register_menu_tab` | `uint32_t (*)(void* ctx, const GtaMenuTabDesc* desc)` | Registers a `MenuHost` tab owned by the plugin (v0.3+). |
| `register_menu_item` | `uint32_t (*)(void* ctx, const GtaMenuItemDesc* desc)` | Registers a `MenuHost` Action (`0`), Toggle (`1`), or Slider (`2`) item (v0.3+). |
| `get_config_str` | `uint32_t (*)(void* ctx, const uint8_t* key_utf8, size_t key_len, uint8_t* out_buf, size_t out_cap, size_t* out_written)` | Reads a merged plugin configuration string (`plugin.toml` + `user/overrides.toml`) (v0.3+). |
| `resolve_address_id` | `uint32_t (*)(void* ctx, uint64_t address_id, uint64_t* out_va)` | Resolves a patch-resilient `AddressLib` ID to a live virtual address (v0.6+). |
| `resolve_native_hash` | `uint32_t (*)(void* ctx, uint64_t canonical_hash, uint64_t* out_current_hash)` | Translates a canonical native hash via `NativeCrossmap` to the active game build hash (v0.6+). |
| `register_hotkey` | `uint32_t (*)(void* ctx, const GtaHotkeyDesc* desc)` | Registers a conflict-aware `HotkeyRegistry` binding (`GtaHotkeyDesc`) (v0.6+). |
| `set_scene_phase_warp` | `int32_t (*)(void* ctx, uint64_t scene_handle, uint8_t profile)` | Sets the active scene phase-warp cadence profile (`0..=3`: linear, snap_apex, heavy_impact, beat_synced) (v0.8+). |
| `set_spring_bone_scale` | `int32_t (*)(void* ctx, uint64_t scene_handle, float scale)` | Scales spring-bone secondary motion amplitude (`>= 0.0`) for an active scene (v0.8+). |
| `set_garment_state` | `int32_t (*)(void* ctx, uint64_t actor_handle, uint8_t slot, uint8_t state)` | Stages a semantic garment transition (`slot 0..=10`, `state 0..=3`) (v0.8+). Since v0.11 returns `GTA_SDK_UNSUPPORTED` (`9`) and stages nothing when the live backend lacks `garment_state`. |
| `get_contact_telemetry` | `int32_t (*)(void* ctx, uint64_t scene_handle, uint64_t corridor_hash, float* out_6_floats)` | Writes 6 floats (`depth_m`, `normalized_depth`, `radial_x`, `radial_z`, `radial_strain`, `axial_velocity_mps`) for an active corridor socket (v0.8+). |
| `register_mutable_hook` | `uint32_t (*)(void* ctx, uint32_t kind, int32_t priority, GtaNativeMutableHookFn callback, void* user_ctx)` | Registers a priority-ordered pre-resolution mutable hook callback receiving `GtaMutableHookEvent*` (v0.9+). |
| `export_rpc` | `uint32_t (*)(void* ctx, uint64_t fn_hash, GtaNativeRpcFn callback, void* user_ctx)` | Exports a host-mediated synchronous RPC endpoint keyed by `(plugin_id_hash, fn_hash)` (v0.9+). |
| `call_export` | `uint32_t (*)(void* ctx, uint64_t plugin_hash, uint64_t fn_hash, const uint8_t* req_utf8, size_t req_len, uint8_t* out_buf, size_t out_cap, size_t* out_written)` | Synchronously invokes another plugin's RPC export without passing raw foreign DLL pointers; returns `GTA_SDK_BUSY` on cycles (v0.9+). |
| `has_export` | `uint32_t (*)(void* ctx, uint64_t plugin_hash, uint64_t fn_hash)` | Returns `GTA_SDK_OK` if the target RPC export is registered, else `GTA_SDK_NOT_FOUND` (v0.9+). |
| `play_clip` | `uint32_t (*)(void* ctx, const GtaPlayClipDesc* desc)` | Stages a 1-line direct `.bclip` or `dict:clip` playback request with optional mask, rate, looping, and fade settings (v0.9+). Since v0.11 returns `GTA_SDK_UNSUPPORTED` (`9`) and stages nothing when the live backend lacks the capability the clip needs (`skeleton_pose` for a bare `.bclip` name, `game_commands` for a `dict:clip` or `pack|clip` reference). |
| `stop_clip` | `uint32_t (*)(void* ctx, uint64_t actor_handle, float blend_out_sec)` | Stops the active direct clip on `actor_handle` (`< 0.0` uses default fade-out, `0.0` = immediate) (v0.9+). |
| `is_playing_clip` | `uint32_t (*)(void* ctx, uint64_t actor_handle, const uint8_t* clip_filter_utf8, size_t clip_filter_len)` | Returns `GTA_SDK_OK` if `actor_handle` is playing a direct clip (matching `clip_filter_utf8` if non-empty), else `GTA_SDK_NOT_FOUND` (v0.9+). |
| `get_event_payload_hash` | `uint64_t (*)(void* ctx)` | Returns the 64-bit `payload_hash` associated with the currently dispatching `OnCustomEvent` or intercepted game event (v0.9+). |
| `direct_touch_grab` | `uint32_t (*)(void* ctx, const GtaDirectTouchGrabDesc* desc)` | Activates or updates a physics-coupled Direct Touch admittance grab target on `(scene_handle, actor_handle, bone_name)` (v0.10+). |
| `direct_touch_release` | `uint32_t (*)(void* ctx, uint64_t scene_handle, uint64_t actor_handle, const uint8_t* bone_name_utf8, size_t bone_name_len)` | Releases an active Direct Touch grab so the bone smoothly settles back to its animation/rest pose (v0.10+). |
| `direct_touch_impulse` | `uint32_t (*)(void* ctx, const GtaDirectTouchImpulseDesc* desc)` | Injects a bounded linear impulse (`<= 120 N*s`) onto a scene actor bone through the Direct Touch admittance solver and opposing-actor momentum transfer (v0.10+). |
| `upsert_xpbd_tether` | `uint32_t (*)(void* ctx, const GtaXpbdTetherDesc* desc)` | Creates or updates an XPBD distance tether (`GTA_XPBD_TETHER_FLAG_UNILATERAL_SLACK` / optional `visual_rope_slot`) between an actor bone and a world anchor (v0.10+). |
| `remove_xpbd_tether` | `uint32_t (*)(void* ctx, uint64_t scene_handle, uint64_t tether_id)` | Removes an active XPBD tether constraint by `tether_id` (v0.10+). |
| `query_capability` | `uint32_t (*)(void* ctx, uint32_t capability_id)` | Returns `GTA_SDK_OK` if the live backend supports `capability_id` (a `GTA_CAPABILITY_*` id) right now, `GTA_SDK_UNSUPPORTED` if it does not or the id is unknown (v0.11+). |
| `upsert_appearance_surface` | `uint32_t (*)(void* ctx, const GtaAppearanceSurfaceDesc* desc)` | Pushes dynamic directional body surface metrics & up to 8 bone-relative socket overrides for an actor into `BodyProfileRegistry` (v0.12+). |
| `clear_appearance_surface` | `uint32_t (*)(void* ctx, uint64_t actor_handle)` | Clears any runtime companion body surface override for `actor_handle` and invalidates its `BodyProfileRegistry` cache entry (v0.12+). |
| `register_micro_solve_hooks` | `uint32_t (*)(void* ctx, const GtaMicroSolveHookDesc* desc)` | Registers priority-ordered zero-allocation two-phase micro-solver callbacks (`on_scene_intent`, `on_pre_ik`, `on_post_ik`) executed directly on the script fiber (v0.12+). |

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
| `GTA_SDK_NOT_FOUND` | `SdkStatus::NotFound` | `7` |
| `GTA_SDK_BUSY` | `SdkStatus::Busy` | `8` |
| `GTA_SDK_UNSUPPORTED` | `SdkStatus::Unsupported` | `9` *(v0.11+: the live backend cannot do this right now; nothing was queued)* |

### Live Backend Capabilities (`query_capability`, v0.11+)

A request the live backend cannot perform used to succeed and do nothing. Since v0.11 the host reports it: `query_capability` answers before you ask, and the host functions listed below return `GTA_SDK_UNSUPPORTED` instead of `GTA_SDK_OK`.

| Id | C constant | Rust constant | Name (Lua `host.supports`) | Supported when |
| :--- | :--- | :--- | :--- | :--- |
| `1` | `GTA_CAPABILITY_GAME_COMMANDS` | `CAPABILITY_GAME_COMMANDS` | `game_commands` | The host is attached to the game and the single-player safety gate is confirmed. Every other capability also needs this one. |
| `2` | `GTA_CAPABILITY_SKELETON_POSE` | `CAPABILITY_SKELETON_POSE` | `skeleton_pose` | Skeleton symbols are configured for this game build and the skeleton hook is installed and armed for writes: `.bclip` playback, IK pins and 6-DoF effectors reach the game. |
| `3` | `GTA_CAPABILITY_GARMENT_CATEGORY` | `CAPABILITY_GARMENT_CATEGORY` | `garment_category` | The clothing-category natives resolve. A slot that maps to no engine category is still refused per request. |
| `4` | `GTA_CAPABILITY_GARMENT_STATE` | `CAPABILITY_GARMENT_STATE` | `garment_state` | A bare slot state change reaches the game. The live game backend has no such path yet, so this is unsupported in-game; the offline mock supports it. |
| `5` | `GTA_CAPABILITY_CUSTOM_BODY_DRAW` | `CAPABILITY_CUSTOM_BODY_DRAW` | `custom_body_draw` | The renderer can draw a bound custom-body mesh (today: the DX12 overlay hook is installed). |
| `6` | `GTA_CAPABILITY_WORLD_PROBE` | `CAPABILITY_WORLD_PROBE` | `world_probe` | World ray and sweep probe natives resolve. |
| `7` | `GTA_CAPABILITY_NATIVE_PROMPT` | `CAPABILITY_NATIVE_PROMPT` | `native_prompt` | Native game prompt natives resolve. |

- **Ids and names are stable.** A new capability takes a new id; an existing one is never renumbered or renamed. An id this host does not know answers `GTA_SDK_UNSUPPORTED`.
- **The answer is live.** It follows the game's state and can change between hooks (the safety gate confirms after load; after a safety trip nothing is supported again). Ask from a hook. In `plugin_init`, and anywhere outside a hook, nothing is supported yet.
- **Offline harnesses.** `backlot-cli conformance` and unit harnesses that publish no backend state answer `GTA_SDK_OK` for every known id, so a plugin's happy path stays testable offline.
- **Functions that return `GTA_SDK_UNSUPPORTED` since v0.11:** `set_garment_state` (needs `garment_state`) and `play_clip` (needs `skeleton_pose` or `game_commands`, see its row above). A plugin built before v0.11 sees a non-zero status it has no name for, which it already treats as a failure. Other queued operations whose pose output cannot reach the game (Direct Touch, XPBD tethers, spring-bone scale) still return `GTA_SDK_OK` because they also change simulation state; the host logs each such operation once per session instead.
- **Not every unsupported operation reports it yet.** Facial expression, playback rate, Euphoria stiffness and velocity handoff, cloth colliders and first-person head visibility are accepted by the live backend and recorded without reaching the game; they have no capability id. Treat them as offline-only (see [`ROADMAP.md` — Known Gaps](/contributing/roadmap/#known-gaps)).
- **Lua:** `host.supports("skeleton_pose")` takes the name column and returns a boolean; `host.set_garment_state` and `host.play_clip` return `false` where the native functions return `GTA_SDK_UNSUPPORTED`.
- **C++ / Rust wrappers:** `backlot::HostApi::supports(GTA_CAPABILITY_SKELETON_POSE)` and `HostApi::supports(CAPABILITY_SKELETON_POSE)` return a `bool` and answer `false` on a host older than v0.11.

### Mutable Hook Verdicts (`GtaHookVerdict` / `HookVerdict`, v0.9+)

| Constant (C) | Variant (Rust) | Value | Effect |
| :--- | :--- | :--- | :--- |
| `GTA_VERDICT_ALLOW` | `HookVerdict::Allow` | `0` | Continue propagation unmodified. |
| `GTA_VERDICT_MODIFY` | `HookVerdict::Modify` | `1` | Commit mutated fields on `GtaMutableHookEvent` and continue lower-priority hooks. |
| `GTA_VERDICT_CANCEL` | `HookVerdict::Cancel` | `2` | Abort propagation immediately and drop/veto the underlying event. |

### Opaque Generational Handles

Entity handles are packed into 64-bit integers (`(gen << 32) | raw`) via `pack_opaque_handle(raw, gen)` and decoded via `unpack_opaque_handle(handle)` in `crates/backlot-plugin-abi/src/lib.rs` (re-exported by `crates/backlot-sdk`). Never dereference handles as raw pointers.

---

## 2. Priority Hook Chains, Tiered Tick Rates, Panic Isolation & Deferred Actions

`HookDispatcher` (`crates/backlot-sdk/src/hooks.rs`) dispatches `GtaHookEvent` / `HookEvent` and `GtaMutableHookEvent` / `MutableHookEvent` payloads across **27 hook kinds** (`GtaHookKind` / `HookKind`, `0..=26`) and collects both per-plugin aggregate latency (`PluginProfileStats`) and per-hook-tier latency (`HookProfileStats`, surfaced in `backlot-cli profile` as `<plugin>::on_tick_sim` and `<plugin>::on_frame`). Across the C-ABI, `HookEvent::kind` is stored as a raw `u32` (never a bare Rust enum); construct events in Rust via `HookEvent::new(HookKind::..., tick, scene_handle, actor_handle, param_hash)` and decode safely via `HookEvent::hook_kind() -> Option<HookKind>` (invalid discriminants are rejected with `SdkStatus::InvalidHandle`):

| Enum Value | C Constant | Rust Variant | Lua Callback |
| :--- | :--- | :--- | :--- |
| `0` | `GTA_HOOK_ON_SCENE_START` | `HookKind::OnSceneStart` | `on_scene_start(ev)` |
| `1` | `GTA_HOOK_ON_SCENE_END` | `HookKind::OnSceneEnd` | `on_scene_end(ev)` |
| `2` | `GTA_HOOK_ON_INPUT_OVERRIDE` | `HookKind::OnInputOverride` | `on_input_override(ev)` |
| `3` | `GTA_HOOK_ON_TICK_1HZ` | `HookKind::OnTick1Hz` | `on_tick_1hz(ev)` |
| `4` | `GTA_HOOK_ON_L2_PROMPT` | `HookKind::OnL2Prompt` | `on_l2_prompt(ev)` |
| `5` | `GTA_HOOK_ON_PROMPT_SELECTED` | `HookKind::OnPromptSelected` | `on_prompt_selected(ev)` |
| `6` | `GTA_HOOK_ON_RADIAL_SELECTED` | `HookKind::OnRadialSelected` | `on_radial_selected(ev)` |
| `7` | `GTA_HOOK_ON_MENU_ACTION` | `HookKind::OnMenuAction` | `on_menu_action(ev)` |
| `8` | `GTA_HOOK_ON_CUSTOM_EVENT` | `HookKind::OnCustomEvent` | `on_custom_event(ev)` |
| `9` | `GTA_HOOK_ON_WITNESS_ALERT` | `HookKind::OnWitnessAlert` | `on_witness_alert(ev)` |
| `10` | `GTA_HOOK_ON_PRE_DEATH` | `HookKind::OnPreDeath` | `on_pre_death(ev)` |
| `11` | `GTA_HOOK_ON_CONSEQUENCE_RESOLVE` | `HookKind::OnConsequenceResolve` | `on_consequence_resolve(ev)` |
| `12` | `GTA_HOOK_ON_HANDOFF` | `HookKind::OnHandoff` | `on_handoff(ev)` |
| `13` | `GTA_HOOK_ON_GAME_TIMER` | `HookKind::OnGameTimer` | `on_game_timer(ev)` |
| `14` | `GTA_HOOK_ON_HOTKEY` | `HookKind::OnHotkey` | `on_hotkey(ev)` |
| `15` | `GTA_HOOK_ON_TICK_SIM` | `HookKind::OnTickSim` | `on_tick_sim(ev)` *(20 Hz fixed-step, `10,000` Lua instr cap)* |
| `16` | `GTA_HOOK_ON_FRAME` | `HookKind::OnFrame` | `on_frame(ev)` *(opt-in via `capabilities = ["on_frame"]`, `3,000` Lua instr cap; native always allowed)* |
| `17` | `GTA_HOOK_ON_GARMENT_STATE_CHANGED` | `HookKind::OnGarmentStateChanged` | `on_garment_state_changed(ev)` |
| `18` | `GTA_HOOK_ON_APPROACH_FAILED` | `HookKind::OnApproachFailed` | `on_approach_failed(ev)` |
| `19` | `GTA_HOOK_ON_ACTOR_DAMAGED` | `HookKind::OnActorDamaged` | `on_actor_damaged(ev)` *(mutable pre-damage interception)* |
| `20` | `GTA_HOOK_ON_MELEE_IMPACT` | `HookKind::OnMeleeImpact` | `on_melee_impact(ev)` *(mutable melee contact interception)* |
| `21` | `GTA_HOOK_ON_WEAPON_FIRED` | `HookKind::OnWeaponFired` | `on_weapon_fired(ev)` *(mutable weapon fire interception)* |
| `22` | `GTA_HOOK_ON_ENTITY_CREATED` | `HookKind::OnEntityCreated` | `on_entity_created(ev)` |
| `23` | `GTA_HOOK_ON_ENTITY_REMOVED` | `HookKind::OnEntityRemoved` | `on_entity_removed(ev)` |
| `24` | `GTA_HOOK_ON_SHOCKING_EVENT` | `HookKind::OnShockingEvent` | `on_shocking_event(ev)` *(mutable AI/shocking event interception)* |
| `25` | `GTA_HOOK_ON_PHYSICAL_IMPACT` | `HookKind::OnPhysicalImpact` | `on_physical_impact(ev)` *(physical contact / bump impact telemetry, `VS4`)* |
| `26` | `GTA_HOOK_ON_WORLD_EVENT` | `HookKind::OnWorldEvent` | `on_world_event(ev)` *(extensible world/witness/law reaction seam, `VS4`)* |

### 3-Tier Periodic Tick Model & Performance Guardrails

- **Tier 1 (`OnTick1Hz = 3`, `1 Hz`):** Survival/needs decay, economy, rumors, and slow ambient logic (`50,000` Lua instruction budget). The off-thread `backlot-cast` ambient NPC sim remains at `1 Hz`.
- **Tier 2 (`OnTickSim = 15`, `20 Hz` default, configurable `10–30 Hz` via `RuntimeHost::set_sim_tick_hz`):** Fixed-timestep gameplay loop for combat parries, spell charging, telekinesis, dodge windows, and active companion micro-AI (`10,000` Lua instruction budget). Uses a hitch-clamped accumulator (`delta.min(0.1s)`) firing **at most 1 dispatch per frame** to prevent spiral-of-death catch-up bursts.
- **Tier 3 (`OnFrame = 16`, `60+ Hz`):** Per-frame hook always available to native C++/Rust/C# plugins and opt-in for Lua plugins declaring `capabilities = ["on_frame"]` in `plugin.toml` (`3,000` Lua instruction budget).
- **Zero-Cost Idle Skipping & Hot-Path Query Refresh:** Lua plugins only register hook callbacks they actually define, and `HookDispatcher::has_active_listeners(kind)` skips `HookQueryState` construction and dispatch completely when no active listeners exist. On `OnTickSim` and `OnFrame`, `RuntimeHost` shares an `Arc<HookQueryState>` across plugins and updates hot fields (`world_tick`, `delta_sec`, `player_handle`, `lock_on_target`, `wanted_level`, `police_bolo`, and live `actors`) in place without cloning cold scene catalogs, entity tags, or layer traces.
- **Framerate-Independent Timing:** Periodic tick events pack quantized elapsed microseconds into `HookEvent::param_hash` (`ev.delta_sec()` / `gta_hook_event_delta_sec(&ev)` / `backlot::event_delta_sec(ev)` / `ev.DeltaSec` in native code; `ev.delta_sec`, `ev.delta_ms`, and `host.get_delta_sec()` in Lua).

### `PassThrough` vs. `Handled`

- Hooks are sorted by **descending `priority`** (`i32`), tie-broken deterministically by **ascending `plugin_id_hash`**.
- Return **`GTA_HOOK_PASS_THROUGH` (`0`)** (`HookResult::PassThrough` / Lua `"pass_through"`) for additive behavior (e.g., UI registration, logging, metrics) so lower-priority plugins continue executing.
- Return **`GTA_HOOK_HANDLED` (`1`)** (`HookResult::Handled` / Lua `"handled"`) to claim the event and stop propagation down the chain (e.g., overriding standard melee input).

### Panic Circuit Breaker & Re-Entrancy Protection

- Every host vtable trampoline (`loader.rs`) and host-dispatched hook closure (`HookDispatcher::dispatch`, including Lua callbacks) runs inside `std::panic::catch_unwind` (with `panic = "unwind"` in `Cargo.toml`). Native C-ABI exports must not unwind across `extern "C"` (the C++17 and Rust templates wrap exports in `try/catch` and `catch_unwind`).
- If a callback panics or returns an `Err(SdkStatus)`, `consecutive_errors` increments. Reaching `max_consecutive_errors` (default `3` in `HookDispatcher::default()`) disables that plugin for that hook chain (`is_plugin_disabled` returns `true`) while the rest of the runtime keeps ticking.
- Nested re-entrant dispatch is blocked with `SdkStatus::ReentrancyDenied` (`4`).

### Deferred Mutation Queue (`HookDispatchContext`)

Plugins never mutate `SceneRunner` or world state inline during a hook chain. Instead, `HookDispatchContext` stages mutations (`DeferredPluginAction::AbortScene`, `TriggerScene`, `SetSceneIntensity`, `SetGarmentState`, `SetCustomMeter`, `AddStatusTag`/`RemoveStatusTag`, `AcquireLease`/`ProposeConsequence`, `RemovePrompt`/`SetPromptState`, `InjectGameEvent`, etc.) for post-hook execution. `RuntimeHost` drains plugin UI updates (`drain_plugin_ui`) before applying deferred actions so single-callback UI registrations followed by prompt visibility/removal calls take effect in order. Invalid or stale `scene_id` handles are rejected immediately with `SdkStatus::InvalidHandle`.

---

## 3. Declarative UI, Prompts, Radial Entries & HUD SDK

To keep third-party plugins decoupled from DirectX / ImGui / Scaleform rendering, `backlot-sdk` provides a bounded, deterministic `UiRegistry` (`crates/backlot-sdk/src/ui.rs`):

- **Capacity & Label Bounds:** `MAX_PROMPTS = 64`, `MAX_RADIAL_ENTRIES = 64`, `MAX_HUD_METERS = 32`, `MAX_UI_LABEL_LEN = 128` bytes. Exceeding capacities returns `SdkStatus::BudgetExceeded` (`5`); labels longer than 128 bytes return `SdkStatus::BufferTooSmall` (`2`); empty labels or zero `id_hash` return `SdkStatus::InvalidHandle` (`1`).
- **Deterministic Ordering:** `prompts()` and `radial_entries()` sort by descending `priority`, then ascending `id_hash`; `hud_meters()` sorts by ascending `id_hash`. Upserting an existing `id_hash` updates the entry in place.

### C / C++ / Rust Native Descriptors (`include/plugin_sdk.h`)

Native plugins invoke these functions during `plugin_init` or inside hook callbacks (see `include/backlot_sdk.hpp` for C++17 and `templates/sample-plugin-rust/src/backlot_wrapper.rs` for Rust):

- **`register_prompt(host_ctx, &GtaPromptDesc)`** (`PromptDesc` in Rust):
  - Fields: `id_hash`, `scene_hash`, `label_utf8` / `label_len`, `input_hint_utf8` / `input_hint_len`, `priority`, `_pad`.
- **`register_radial_entry(host_ctx, &GtaRadialEntryDesc)`** (`RadialEntryDesc` in Rust):
  - Fields: `id_hash`, `category_hash`, `action_hash`, `label_utf8` / `label_len`, `priority`, `_pad`.
- **`set_hud_meter(host_ctx, &GtaHudMeterDesc)`** (`HudMeterDesc` in Rust):
  - Fields: `id_hash`, `meter_key_hash`, `label_utf8` / `label_len`, `value_norm` (finite values clamped to `0.0..=1.0`, non-finite coerced to `0.0`), `visible` (`0` or non-zero).
- **`register_hotkey(host_ctx, &GtaHotkeyDesc)`** (`HotkeyDesc` in Rust, v0.6+):
  - Fields: `action_id_hash`, `default_vk`, `modifiers` (`1=Shift, 2=Ctrl, 4=Alt`), `label_utf8` / `label_len`, `allow_conflict`, `_pad`.

### Declarative `menu.toml` & Settings Persistence (`schemas/menu.schema.json`)

Plugins can place an optional `menu.toml` alongside `plugin.toml` to declare a Pause Menu tab, items (`toggle`, `slider`, `choice`, `action`, `read_only`), and `[[hotkeys]]` with zero code. `HotkeyRegistry` arbitrates collisions deterministically, and user changes persist atomically to `%LOCALAPPDATA%\Backlot\user\menu_settings.json`.

### Lua 5.4 Host API Reference (93 `host.*` Functions)

> **Full Per-Function Reference, Cookbook & IDE Autocomplete:** See [`docs/lua-api-reference.md`](/plugins/lua-api-reference/) for exact parameter types, return table schemas, and 11 genre recipes, and drop [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) into VS Code / Cursor / Neovim (LuaLS) for inline docs and autocomplete.

- **Core / Config / Events / RPC / Cosave:**
  - `host.intern(s)`, `host.get_config(key)`, `host.log(level, msg)`, `host.verify_view_epoch(view_tick)`, `host.import(rel_path)` *(sandboxed to plugin dir, <= 2 MiB; `log` persists even on error rollback)*
  - `host.get_save_data(key)`, `host.set_save_data(key, value)` *(namespaced `GTASIM1` cosave)*
  - `host.emit_event(topic_str, actor_opt?, payload_opt?)` *(inter-plugin `OnCustomEvent` bus forwarding `payload_hash`)*
  - `host.export(fn_name, callback)`, `host.call_export(plugin_id, fn_name, payload?)`, `host.has_export(plugin_id, fn_name)` *(synchronous host-mediated RPC with `Busy` cycle protection)*
  - `host.supports(name)` *(live backend capability check by name, e.g. `"skeleton_pose"` or `"garment_state"`; the names are the ones in [Live Backend Capabilities](#live-backend-capabilities-query_capability-v011); unknown names return `false`, never an error)*
  - `host.inject_game_event(event_hash, opts?)` *(native/custom RAGE shocking or AI event injection via `Rage9Bridge`)*
- **UI, Menu & Hotkeys:**
  - `host.register_prompt(id_str, scene_id_str, label, input_hint?, priority)`
  - `host.register_native_prompt(id_str, label, opts?)` *(Press/Release/Hold/Mash mode, `target_entity`, `group_id`, `tab_index`, `radius_m`, `visible`, `enabled`)*
  - `host.remove_prompt(id_str)`, `host.set_prompt_state(id_str, visible, enabled)`
  - `host.register_radial(id_str, category_str, action_str, label, priority)`
  - `host.set_hud_meter(id_str, meter_key_str, label, value_norm, visible)`
  - `host.register_menu_tab(tab_id_str, title, priority)`
  - `host.register_menu_toggle(tab_id_str, item_id_str, label, default_bool, priority)`
  - `host.register_menu_slider(tab_id_str, item_id_str, label, default_val, min_val, max_val, step_val, priority)`
  - `host.register_menu_action(tab_id_str, item_id_str, label, priority)`
  - `host.get_menu_toggle(item_id)`, `host.get_menu_slider(item_id)`, `host.get_menu_choice(item_id)` *(live `MenuHost` values reflected on ticks & menu actions)*
  - `host.register_hotkey(action_id, label, vk_code, modifiers_opt?, allow_conflict_opt?)`
- **Scene Control & Queries:**
  - `host.queue_abort_scene(scene_handle)`, `host.queue_trigger_scene(scene_id_str, actor_handle_or_tbl, anchor_str_opt?)`
  - `host.query_scenes(filter?)`, `host.set_scene_intensity(scene_handle, intensity)`, `host.submit_scene_input(scene_handle, role, action)`
  - `host.jump_to_node(scene_handle, node_id, opts?)`, `host.set_scene_phase_warp(scene_handle, profile)`, `host.get_contact_telemetry(scene_handle, socket_id)`, `host.set_spring_bone_scale(scene_handle, scale)`
  - `host.set_garment_state(actor, slot, state)`, `host.get_garment_state(actor, slot)` *(`set_garment_state` returns `false` and stages nothing when the live backend lacks `garment_state`)*
  - `host.play_clip(actor, clip_ref, opts?)`, `host.stop_clip(actor, blend_out_sec?)`, `host.is_playing_clip(actor, clip_filter?)` *(`play_clip` returns `false` and stages nothing when the live backend lacks `skeleton_pose` / `game_commands`)*
- **World, Actors, Vehicles & Meters:**
  - `host.query_actor(actor_handle)`, `host.get_core_meter(actor_handle, meter)`, `host.get_custom_meter(actor_handle, key_str)`, `host.set_custom_meter(actor_handle, key, value, decay_opt?, min_opt?, max_opt?)`
  - `host.get_player()`, `host.get_lock_on_target()`, `host.get_wanted_level()`, `host.find_nearby_actors(x, y, z, radius_m)`
  - `host.get_vehicles()`, `host.get_game_clock()`, `host.get_delta_sec()`, `host.get_world_tick()`
- **Tags, Wearables, Police BOLO & Layer Traces:**
  - `host.add_status_tag(actor_handle, tag, duration_opt?)`, `host.remove_status_tag(actor_handle, tag)`
  - `host.get_entity_tags(actor_handle)`, `host.has_entity_tag(actor_handle, tag_str)`
  - `host.get_wearables(actor_handle)`, `host.set_wearable(actor_handle, wearable_name, equipped, prop_hash_opt?)`, `host.get_police_bolo(actor_opt?)`, `host.trace_anim_layers(actor_handle)`
- **Living-World Guardrails (Leases, Consequences, Pacify, VIP, Timers):**
  - `host.acquire_lease(actor_handle, scope_val, priority_opt?, ttl_opt?, mask_opt?)`, `host.release_leases()`
  - `host.propose_consequence(target_actor, category, consequence, priority, weight, handoff_scene_opt?)`
  - `host.set_lethal_interception(actor_handle, enabled, floor_opt?)`, `host.set_pacified(actor_a, actor_b, pacified, clear_combat_opt?)`
  - `host.promote_actor_vip(actor_handle, alias_opt?)`, `host.set_game_timer(actor_handle, key, delay_game_sec, repeat_opt?)`

Lua UI and menu calls are staged per script load or callback (`staged_prompts`, `staged_radial`, `staged_meters`, `staged_menu_tabs`, `staged_menu_items`) and committed only when the chunk or hook finishes cleanly without error or budget exhaustion. Hosts drain dynamic updates via `LoadedPluginSet::drain_all_ui_into` and `LoadedPluginSet::drain_all_menu_into`. When `RuntimeHost` drains menu actions in `guarded_tick`, it automatically persists updated values to `%LOCALAPPDATA%\Backlot\user\menu_settings.json` and refreshes `HookQueryState.menu_values`, while `sync_ui_prompts_into` diffs `UiRegistry` to emit `SyncNativePrompt` / `RemoveNativePrompt` commands cleanly.

---

## 4. Hardened Lua 5.4 Sandbox (`LuaPluginSandbox`)

`LuaPluginSandbox` (`crates/backlot-sdk/src/lua_sandbox.rs`) runs vendored **Lua 5.4** via `mlua` with only `StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH` loaded and strict isolation:

- **Stripped Globals, Finalizers & DoS Vectors:**
  - `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`, `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, and `warn` are all set to `nil`, along with `string.find`, `string.match`, `string.gmatch`, and `string.gsub`. Text-only chunks are enforced (`ChunkMode::Text`).
  - `setmetatable` is wrapped to reject tables defining `__gc` or `__close` metamethods.
- **64-Bit Hash Preservation & Key Caps:** `host.intern(str)` losslessly bitcasts the 64-bit `u64` hash (`hash_canonical_str`) into a signed Lua 5.4 64-bit integer (`i64`) so high-bit hashes match `ev.param_hash` without float53 precision loss. `host.intern` and all Lua UI string keys (`id_str`, `scene_id_str`, `category_str`, `action_str`, `meter_key_str`) are capped at `MAX_INTERN_KEY_LEN` (`1024` bytes).
- **Automatic Tick Epoch Enforcement:** Hook callbacks receive an epoch-enforced `HookEventView` userdata; reading any field (`ev.tick`, `ev.scene_handle`, `ev.actor_handle`, `ev.param_hash`, `ev.delta_sec`, `ev.delta_ms`) outside the active tick epoch automatically raises a Lua runtime error. Scripts may also call `host.verify_view_epoch(ev.tick)` explicitly to assert the active tick epoch.
- **Instruction & Memory Budgets:**
  - `set_memory_limit` caps heap allocation using the unified `4 MiB` default (`DEFAULT_LUA_MEMORY_BYTES`) across `load_plugins_from_dir`, `backlot-cli abi-check`, and `backlot-cli conformance`.
  - A persistent `LUA_MASKCOUNT` hook stays installed for the entire lifetime of the VM (including `Drop` / `lua_close`, with a `1,000`-instruction drop guard), checking execution every `1,000` instructions against the per-hook budget (`DEFAULT_LUA_INSTRUCTION_BUDGET` = `50,000` for `OnTick1Hz` & event hooks, `DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET` = `10,000` for `OnTickSim`, `DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET` = `3,000` for opt-in `OnFrame`; minimum floor `1,000`) and returning `SdkStatus::BudgetExceeded` (`5`) on runaway loops.
- **Staged Rollback on Failure:** If a Lua callback errors or exceeds its instruction/memory budget, `active_tick` resets to `u64::MAX` and all staged actions (`MAX_STAGED_ACTIONS = 64`) and staged UI registrations from that invocation are cleared rather than committed.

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

### Direct Touch & XPBD Tether Control (Epic #26, ABI v0.10 / Lua 5.4 / CLI)

Plugins and external tools can manipulate active scene bones mid-scene while conserving linear momentum across colliding actors and settling cleanly when released:

- **C++17 (`include/backlot_sdk.hpp`) / Rust (`HostApi`):** `direct_touch_grab(scene, actor, "SKEL_R_Hand", {x, y, z}, 1.2f)`, `direct_touch_impulse(scene, actor, "SKEL_Spine3", {ix, iy, iz})`, `direct_touch_release(scene, actor, "SKEL_R_Hand")`, `upsert_xpbd_tether(...)`, and `remove_xpbd_tether(scene, tether_id)`.
- **Lua 5.4 (`host.*`):** `host.direct_touch_grab(scene, actor, bone, x, y, z, stiffness?)`, `host.direct_touch_release(scene, actor, bone)`, `host.direct_touch_impulse(scene, actor, bone, ix, iy, iz)`, `host.upsert_tether({...})`, and `host.remove_tether(scene, tether_id)`.
- **Live Studio CLI (`backlot-cli`):** `backlot-cli live direct-touch <grab|release|impulse>` and `backlot-cli live tether <set|remove>`.

---

## 5. Automatic `/plugins` Loading, `plugin.toml` & Standalone `backlot-menu`

`crates/backlot-sdk/src/plugin_dir.rs` provides automatic, fault-isolated discovery and loading for `/plugins` directories:

- `discover_plugin_paths(dir)` scans `dir` and immediate subdirectories (`depth <= 1`) deterministically for `.lua` scripts and platform native plugin binaries (`.dll` on Windows, `.dylib` on macOS, `.so` on Linux). Missing directories return `Ok(vec![])`.
- **Optional `plugin.toml` manifests (`plugin_manifest.rs`):** Subdirectories may include a `plugin.toml` (`id`, `name`, `version`, `entry`, `kind`, `enabled`, `dependencies`, `capabilities`, `default_config`). Add `capabilities = ["on_frame"]` to opt a Lua plugin into per-frame `on_frame(ev)` callbacks. `load_plugins_from_dir_with_config` topologically sorts manifested plugins by `dependencies`, merges `user/overrides.toml` `[plugin_config]` overrides, and wires `MenuHost` + `HookDispatcher` + `UiRegistry`.
- **Standalone `backlot-menu` (`include/backlot_menu.h` & `crates/backlot-menu-asi`):** Mods that only want a Pause Menu / settings drawer without full Backlot can target `include/backlot_menu.h` (`BacklotMenu.asi` or `backlot-asi` with `menu` feature enabled). `backlot-menu` also provides `InputArbiter` (focus stack + 200 ms post-close grace suppression) and `NativeDatabindingMenuBackend`, while `include/backlot_menu.h` exposes `backlot_menu_{get,set}_{toggle,slider,choice}` and `backlot_menu_drain_action`. See `templates/sample-menu-mod/menu_mod.cpp`.
- **Lifetime retention & safe unload:** `LoadedPluginSet` retains loaded native plugin libraries (`native_plugins: Vec<LoadedNativePlugin>`) and Lua sandboxes, and `LoadedPluginSet::unload(&mut dispatcher)` unregisters hooks and invokes optional `plugin_shutdown()` before unloading dynamic libraries.
- **Fault isolation:** Any script or native binary that exceeds size limits or fails ABI negotiation, dependency resolution, initialization, or Lua sandbox loading is recorded in `LoadedPluginSet.failures` without preventing healthy sibling plugins from loading.

---

## 6. Starter Templates & Building Native Plugins

All three starter templates live under `templates/` (C++17, Rust `cdylib`, and Lua 5.4):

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
- **Lua 5.4 (`templates/sample-plugin-lua/plugin.lua` & `plugin.toml`):**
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
- `I0615` / `E0615`: Tiered periodic ticks (`OnTickSim` 10k Lua instruction cap, `OnFrame` 3k Lua instruction cap), circuit breaker isolation, and zero-cost idle-listener tracking.
- `I0616` / `E0616`: Phase 4–5 Lua `host.*` APIs (corridor telemetry, phase warp, spring bone scale, garment state, appearance lease) and transactional rollback on instruction-budget exhaustion.
- `I0617` / `E0617`: Synchronous inter-mod RPC (`Busy` re-entrancy cycle guard), mutable pre-resolution event hooks, direct `play_clip` APIs, and transactional rollback (the feature set added in C-ABI v0.9; the check runs against the current ABI).