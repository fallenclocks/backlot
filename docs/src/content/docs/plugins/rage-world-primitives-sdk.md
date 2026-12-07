---
title: "Backlot RAGE World, Physics & Event Primitives SDK (`VS4`)"
description: "Composable RAGE physics, law, shocking event, and environment primitives (VS4) over C-ABI and Lua 5.4."
---

> **Architecture Rule — Platform, Not Hardcoded Behaviors:** Backlot core exposes safe, low-level RAGE engine primitives over C-ABI `v0.12` and Lua 5.4 (`host.*`). Game-specific rules (law escalation, fleeing/investigating reactions, wet-ground slip physics, camera shake) live in third-party Lua/native plugins—never hardcoded into `Backlot.asi`.

---

## 1. Physics & Euphoria Primitives (`CFragInstNM` / `SceneCommand`)

| Lua 5.4 API | Signature | Effect |
| :--- | :--- | :--- |
| `host.trigger_euphoria` | `(actor_handle, preset_str, duration_ms, stiffness?) -> boolean` | Queues `SceneCommand::SetEuphoriaStiffness` with bounded stiffness (`0.0..=1.0`, default `0.45`) and duration (`1..=30000` ms). |
| `host.apply_actor_impulse` | `(actor_handle, ix, iy, iz, bone_name?) -> boolean` | Emits `PedCommand::ApplyImpulse` clamped safely to `<= 120.0 N*s` on the target bone (`resolve_bone_id`) or root body. |
| `host.direct_touch_grab` / `impulse` / `release` | See [Lua API Reference](/plugins/lua-api-reference/) | Live operational-space admittance ODE grabs with opposing-actor momentum transfer (Epic `#26`, C-ABI `v0.10`). |
| `OnPhysicalImpact` (`25`) | `on_physical_impact(ev)` / `GTA_HOOK_ON_PHYSICAL_IMPACT` | Fires when a physical contact or bump impact occurs on a tracked entity. |

---

## 2. RAGE Events, Witnesses & Law Interop (`CEvent` / `CShockingEvents` / `CWanted`)

| Primitive | Signature | Effect |
| :--- | :--- | :--- |
| `host.set_wanted_level` | `(level: 0..=6) -> boolean` | Dispatches `PedCommand::SetWantedLevel` into RAGE / `MockBridge`. |
| `host.emit_shocking_event` | `(event_type_str, x, y, z, radius_m, source_actor?) -> boolean` | Emits `PedCommand::EmitShockingEvent` (`radius_m` in `0.0..=250.0` m). |
| `host.instruct_ped_reaction` | `(actor_handle, reaction_str, target_actor?) -> boolean` | Sends `PedCommand::InstructReaction` (`"flee"`, `"investigate"`, `"dialogue"`, `"calm"`). |
| `OnShockingEvent` (`24`) | `on_shocking_event(ev)` -> `"allow" \| "modify" \| "cancel"` | Mutable pre-resolution interception on incoming `EventInterceptionPipeline` events. |
| `OnWorldEvent` (`26`) | `on_world_event(ev)` -> `"pass_through" \| "handled"` | Extensible seam for witness/law/reaction packs to layer cleanly onto Backlot without bloating the animation kernel. |

---

## 3. Read-Only Environment & Atmosphere Telemetry

```lua
local RAIN = host.intern("rain")

function on_tick_1hz(ev)
    local env = host.get_environment()
    if env.weather_hash == RAIN and env.wetness > 0.6 and env.interior_id == 0 then
        host.emit_shocking_event("slip_hazard", 0.0, 0.0, 0.0, 12.0, ev.actor_handle)
        host.instruct_ped_reaction(ev.actor_handle, "flee", ev.actor_handle)
        return "handled"
    end
    return "pass_through"
end
```

`host.get_environment()` returns `{ weather_hash, precipitation, wetness, time_of_day_sec, ambient_light, interior_id, ground_material_hash }`, populated from `WorldSnapshot.environment` in [`crates/backlot-runtime/src/lib.rs`](https://github.com/fallenclocks/backlot/blob/main/crates/backlot-runtime/src/lib.rs).

---

## 4. Native C++17 Hook Registration (`include/backlot_sdk.hpp`)

```cpp
uint32_t on_impact(void*, const GtaHookEvent* ev) {
    // React to physical bump / world event telemetry cleanly via GtaHookKind 25 / 26.
    return GTA_HOOK_PASS_THROUGH;
}

void init_vs4(const GtaHostApiVTable* vt) {
    backlot::HostApi host(vt);
    host.register_hook(GTA_HOOK_ON_PHYSICAL_IMPACT, 50, &on_impact);
    host.register_hook(GTA_HOOK_ON_WORLD_EVENT, 50, &on_impact);
}
```