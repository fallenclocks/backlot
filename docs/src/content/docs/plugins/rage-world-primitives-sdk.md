---
title: "Backlot RAGE World, Physics & Event Primitives SDK (`VS4`)"
description: "Composable RAGE physics, law, shocking event, and environment primitives (VS4) in Lua 5.4."
---

:::caution[Offline-Only Preview & Lua-Only Primitives]
Most **VS4** world, law, and Euphoria operations are **offline-only** today:
- In **C-ABI `v0.12`**, world primitives are exposed in **Lua 5.4 (`host.*`) only** — `GtaHostApiVTable` does not expose `trigger_euphoria`, `apply_actor_impulse`, `set_wanted_level`, `emit_shocking_event`, `instruct_ped_reaction`, `get_environment`, or reputation calls.
- In live `RDR2.exe` sessions today, only `host.set_wanted_level` is `wired-but-unverified`. `trigger_euphoria`, `instruct_ped_reaction`, and `inject_game_event` end in a recording stub or no-op, `host.adjust_world_reputation` is a live no-op, and `host.get_environment()` / `host.get_world_reputation()` are not yet populated by live snapshot capture.
- Hooks `GTA_HOOK_ON_PHYSICAL_IMPACT` (`25`) and `GTA_HOOK_ON_WORLD_EVENT` (`26`) can be registered by a plugin, **but have no runtime dispatch site yet and never fire today**.
:::

> **Architecture Rule — Platform, Not Hardcoded Behaviors:** Backlot exposes low-level primitives over Lua 5.4 (`host.*`) so game-specific rules (law escalation, fleeing/investigating reactions, wet-ground slip physics) live in third-party plugins — never hardcoded into `Backlot.asi`.

---

## 1. Physics & Euphoria Primitives (`CFragInstNM` / `SceneCommand`)

| Lua 5.4 API | Signature | In-Game Status Today | Effect |
| :--- | :--- | :--- | :--- |
| `host.trigger_euphoria` | `(actor_handle, preset_str, duration_ms, stiffness?) -> boolean` | `offline-only` (recording stub) | Queues `SceneCommand::SetEuphoriaStiffness` with bounded stiffness (`0.0..=1.0`, default `0.45`) and duration (`1..=30000` ms). |
| `host.apply_actor_impulse` | `(actor_handle, ix, iy, iz, bone_name?) -> boolean` | `offline-only` | Emits `PedCommand::ApplyImpulse` clamped safely to `<= 120.0 N*s` on the target bone (`resolve_bone_id`) or root body. |
| `host.direct_touch_grab` / `impulse` / `release` | See [Lua API Reference](/plugins/lua-api-reference/) | `wired-but-unverified` (C-ABI `v0.10+` & Lua) | Live operational-space admittance ODE grabs with opposing-actor momentum transfer (pose visible when `skeleton_pose` is supported). |
| `OnPhysicalImpact` (`25`) | `on_physical_impact(ev)` / `GTA_HOOK_ON_PHYSICAL_IMPACT` | **Never fires today** (no dispatch site) | Reserved hook kind for physical contact or bump impacts. |

---

## 2. RAGE Events, Witnesses, Law & Reputation (`CEvent` / `CShockingEvents` / `CWanted`)

| Primitive | Signature | In-Game Status Today | Effect |
| :--- | :--- | :--- | :--- |
| `host.set_wanted_level` | `(level: 0..=6) -> boolean` | `wired-but-unverified` | Dispatches `PedCommand::SetWantedLevel` into RAGE / `MockBridge` (RDR2/GTA V clamp effective stars to `5`). |
| `host.emit_shocking_event` | `(event_type_str, x, y, z, radius_m, source_actor?) -> boolean` | `offline-only` (recording stub) | Emits `PedCommand::EmitShockingEvent` (`radius_m` in `0.0..=250.0` m). |
| `host.instruct_ped_reaction` | `(actor_handle, reaction_str, target_actor?) -> boolean` | `offline-only` (no-op) | Sends `PedCommand::InstructReaction` (`"flee"`, `"investigate"`, `"dialogue"`, `"calm"`). |
| `host.get_world_reputation` | `() -> integer` (`-320..=320`) | `offline-only` (reads `0` live) | Reads the current world/Honor reputation score. |
| `host.adjust_world_reputation` | `(delta: -1000..=1000) -> boolean` | `offline-only` (no-op live) | Stages a non-zero world reputation / Honor delta. |
| `OnShockingEvent` (`24`) | `on_shocking_event(ev)` -> `"allow" \| "modify" \| "cancel"` | Fires only on plugin-injected events | Mutable pre-resolution interception on incoming `EventInterceptionPipeline` events. |
| `OnWorldEvent` (`26`) | `on_world_event(ev)` -> `"pass_through" \| "handled"` | **Never fires today** (no dispatch site) | Reserved seam for future world/witness/law reaction packs. |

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

`host.get_environment()` returns `{ weather_hash, precipitation, wetness, time_of_day_sec, ambient_light, interior_id, ground_material_hash }`, populated from `WorldSnapshot.environment` in [`crates/backlot-runtime/src/lib.rs`](https://github.com/fallenclocks/backlot/blob/main/crates/backlot-runtime/src/lib.rs) *(tested on `MockBridge` today; not yet filled by live RDR2 capture)*.

---

## 4. Mutable Interception & Planned Native C++17 Hook Registration

Today, `OnShockingEvent` (`24`) and `OnActorDamaged` (`19`) intercept events in C++17 via `register_mutable_hook` (while `GTA_HOOK_ON_PHYSICAL_IMPACT` `25` and `GTA_HOOK_ON_WORLD_EVENT` `26` register cleanly without a live dispatch site yet):

```cpp
#include "backlot_sdk.hpp"

uint32_t on_shocking_event(void*, GtaMutableHookEvent* ev) {
    // Halve reaction radius on incoming shocking events (fires for plugin-injected events today)
    ev->radius_m *= 0.5f;
    return GTA_VERDICT_MODIFY;
}

void init_vs4(const GtaHostApiVTable* vt) {
    if (!vt || !vt->register_mutable_hook) return;
    vt->register_mutable_hook(vt->host_ctx, GTA_HOOK_ON_SHOCKING_EVENT, 50, &on_shocking_event, nullptr);
}
```