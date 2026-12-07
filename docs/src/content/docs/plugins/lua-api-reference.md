---
title: "Backlot Lua 5.4 API Reference & Modder Cookbook"
description: "Per-function Lua 5.4 host.* API reference (93 functions) and 11 CI-tested genre cookbook recipes."
---

> **SDK Version:** `v0.12` (93 `host.*` APIs · 27 hooks) · **Runtime:** Hardened Lua 5.4 (`mlua`) · **IDE Autocomplete:** [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua)
>
> Looking for C-ABI v0.12 / C++17 / Rust bindings or sandbox security details? See [`plugin-sdk-guide.md`](/plugins/plugin-sdk-guide/).  
> Looking for zero-code body/wardrobe override packs & `.bsdf` baking? See [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/).

---

## Quick Setup for IDE Autocomplete (VS Code / Cursor / Neovim)

Install the **Lua Language Server (LuaLS)** extension and drop [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) into your plugin workspace (or point `Lua.workspace.library` at Backlot's `types/` folder). Every `host.*` function, return table field, and `on_*` callback immediately gets inline docs, autocomplete, and type checks.

---

## Sandbox & Staging Rules at a Glance

* **Available stdlibs:** `table`, `string` *(excluding pattern functions `find`/`match`/`gmatch`/`gsub`)*, `utf8`, `math`.
* **Disabled globals:** `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`, `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, `warn`, plus `__gc` / `__close` metamethods. Use `host.import("rel/file.lua")` for multi-file plugins.
* **Budgets & Caps:** `4 MiB` Lua heap limit · per-tier instruction budgets (**`50,000`** for `on_tick_1hz` & event hooks, **`10,000`** for 20 Hz `on_tick_sim`, **`3,000`** for opt-in `on_frame` requiring `capabilities = ["on_frame"]` in `plugin.toml`) · `64` staged actions per callback (`MAX_STAGED_ACTIONS`) · `1,024` bytes max key length (`MAX_INTERN_KEY_LEN`) · `4,096` bytes max cosave value.
* **Transactional Rollback:** All mutating/UI calls (`queue_trigger_scene`, `set_custom_meter`, `register_*`, `acquire_lease`, etc.) are **staged** and only committed if the chunk or hook returns cleanly without error or budget exhaustion.
* **Hook Return Values:** Return `"handled"` to stop lower-priority plugins from receiving the event, or `"pass_through"` (or `nil`) to continue propagation. Pre-resolution mutable event hooks (`on_actor_damaged`, `on_melee_impact`, `on_weapon_fired`, `on_shocking_event`) also accept `"allow"`, `"modify"`, or `"cancel"` (or a field-override table).
* **Tick Epoch Guard:** Every hook receives `ev` (`ev.tick`, `ev.scene_handle`, `ev.actor_handle`, `ev.param_hash`, `ev.payload_hash`, `ev.delta_sec`, `ev.delta_ms`). Never cache `ev` across ticks—reading a stale `ev` raises an error.

---

## 1. Core, Config, Imports, Events & Cosave

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.intern(s)` | `s: string` (`<= 1024 B`) | `integer` (`i64`) | Losslessly computes Backlot's 64-bit FNV-1a hash (`InternedId`). Cache hashes at top-level load time to compare against `ev.param_hash`. |
| `host.get_config(key)` | `key: string` | `string \| nil` | Reads merged plugin settings from `plugin.toml` `[default_config]` overridden by `%LOCALAPPDATA%\Backlot\user\overrides.toml`. |
| `host.log(level, msg)` | `level: string`, `msg: string` | `boolean` | Writes a non-transactional structured log entry (`"debug"`, `"info"`, `"warn"`, `"error"`) to `logs/backlot.log` (preserved even if the callback errors/rolls back). |
| `host.verify_view_epoch(view_tick)` | `view_tick: integer` | `boolean` | Explicitly asserts `view_tick` matches the currently executing hook tick; throws a runtime error on stale ticks. |
| `host.import(rel_path)` | `rel_path: string` | `any` | Loads and evaluates a sibling Lua file inside your plugin directory (`<= 2 MiB`, text-only, path-traversal blocked, circular imports rejected). |
| `host.get_save_data(key)` | `key: string` | `string \| nil` | Reads a string from this plugin's isolated namespace in the current save slot's `GTASIM1` sidecar file. |
| `host.set_save_data(key, value)` | `key: string`, `value: string` (`<= 4096 B`) | `boolean` | Persists a string in this plugin's `GTASIM1` cosave namespace (up to 256 keys per plugin). Returns `false` on empty key or oversized value. |
| `host.emit_event(topic, actor?, payload?)` | `topic: string`, `actor?: integer`, `payload?: string \| integer` | `boolean` | Publishes an async inter-plugin event dispatched to all plugins defining `on_custom_event(ev)` (`ev.param_hash` = topic hash, `ev.payload_hash` = payload hash). |
| `host.export(fn_name, callback)` | `fn_name: string`, `callback: function` | `boolean` | Registers a synchronous host-mediated RPC export callable by other plugins via `host.call_export`. |
| `host.call_export(plugin_id, fn_name, payload?)` | `plugin_id, fn_name: string \| integer`, `payload?: string` | `boolean, string \| nil, string` | Calls another plugin's exported RPC synchronously (`ok, result_or_nil, status_str`). Re-entrant cycles return `"busy"`. |
| `host.has_export(plugin_id, fn_name)` | `plugin_id, fn_name: string \| integer` | `boolean` | Returns `true` if `plugin_id` has an active RPC export `fn_name`. |
| `host.supports(name)` | `name: string` | `boolean` | Returns `true` if the live backend supports the named capability right now (see [Live Backend Capabilities](#live-backend-capabilities-hostsupports)). An unknown name returns `false`, never an error. |
| `host.inject_game_event(event_hash, opts?)` | `event_hash: integer \| string`, `opts?: { source_actor?, target_actor?, pos?, radius_m? }` | `boolean` | Stages injecting a native or custom RAGE game/shocking event into `Rage9Bridge` (`string` is lowercase JOAAT-hashed; `radius_m` defaults to `15.0`). |

### Live Backend Capabilities (`host.supports`)

Some requests cannot be carried out by the backend that is running: the skeleton hook may not be armed for this game build, a garment slot may have no engine path, or the single-player safety gate may not have confirmed yet. Those requests used to return `true` and do nothing. `host.supports(name)` tells you beforehand, and the functions listed under the table now answer `false`.

| Name | Supported when |
| :--- | :--- |
| `game_commands` | The host is attached to the game and the single-player safety gate is confirmed. Every other capability also needs this one. |
| `skeleton_pose` | Bone pose writes reach the game: `.bclip` playback, IK pins and 6-DoF effectors. |
| `garment_category` | Clothing categories can be removed, re-stated or swapped (what scene wardrobe actions use). |
| `garment_state` | A bare slot state set with `host.set_garment_state` changes the game. The live game backend has no path for this yet; the offline mock does. |
| `custom_body_draw` | A bound custom-body mesh can be drawn. |
| `world_probe` | World ray and sweep probes answer. |
| `native_prompt` | Native game prompts can be registered. |

* **Names are stable.** New capabilities get new names; an unknown name returns `false`.
* **The answer is live.** It can change between callbacks (the safety gate confirms after load; after a safety trip nothing is supported). Ask inside the hook that needs it rather than caching the answer at load time. Outside a hook callback (top-level script load, RPC export handlers) nothing is supported.
* **Functions that return `false` and stage nothing when the capability is missing:** `host.set_garment_state` (needs `garment_state`) and `host.play_clip` (needs `skeleton_pose` for a bare `.bclip` name, `game_commands` for a `dict:clip` / `dict|clip` reference). Their signatures are unchanged.
* **Other pose-driven calls** (Direct Touch, XPBD tethers, spring-bone scale) still return `true` because they also change simulation state; check `host.supports("skeleton_pose")` to know whether the result is visible in-game. The host logs each unsupported operation once per session in `logs/backlot.log`.
* **Offline tools** (`backlot-cli conformance`, `sim`) publish no backend state, so every known name answers `true` there and your happy path stays testable.

```lua
function on_scene_start(ev)
    if host.supports("garment_state") then
        host.set_garment_state(ev.actor_handle, "top", "open")
    else
        host.log("info", "garment states are not available on this backend; skipping")
    end
    return "pass_through"
end
```

---

## 2. UI, Pause Menu & Hotkeys

> **Tip:** For static settings tabs and default hotkeys, you can also declare a zero-code `menu.toml` alongside `plugin.toml` (`schemas/menu.schema.json`). Use the Lua calls below when you want dynamic runtime menus or HUD updates.

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.register_prompt(id, scene_id, label, input_hint?, priority)` | `id, scene_id, label: string`, `input_hint?: string`, `priority: integer` | `boolean` | Registers/updates a contextual L2 focus prompt. Set `scene_id = ""` to handle selection manually in `on_prompt_selected(ev)`. |
| `host.register_native_prompt(id, label, opts?)` | `id, label: string`, `opts?: { scene_id?, input_hint?, priority?, mode?, hold_ms?, mash_count?, target_entity?, group_id?, tab_index?, radius_m?, visible?, enabled? }` | `boolean` | Registers/updates a rich native RAGE prompt supporting `"press"`, `"release"`, `"hold"`, and `"mash"` modes, entity attachment, group/tab organization, and live state. |
| `host.remove_prompt(id)` | `id: string` | `boolean` | Removes a registered prompt and dispatches native prompt deletion. |
| `host.set_prompt_state(id, visible, enabled)` | `id: string`, `visible: boolean`, `enabled: boolean` | `boolean` | Updates prompt visibility and enabled state and syncs it to the native UI bridge. |
| `host.register_radial(id, category, action, label, priority)` | `id, category, action, label: string`, `priority: integer` | `boolean` | Adds/updates a Backlot radial wheel slice. Selection triggers `on_radial_selected(ev)` with `ev.param_hash == host.intern(action)`. |
| `host.set_hud_meter(id, meter_key, label, value_norm, visible)` | `id, meter_key, label: string`, `value_norm: number`, `visible: boolean` | `boolean` | Displays or updates a normalized HUD bar (`0.0..=1.0`). Great for stamina, composure, suspicion, mana, or temperature widgets. |
| `host.register_menu_tab(tab_id, title, priority)` | `tab_id, title: string`, `priority: integer` | `boolean` | Creates a plugin-owned tab in `BacklotMenu`. |
| `host.register_menu_toggle(tab_id, item_id, label, default_bool, priority)` | `tab_id, item_id, label: string`, `default_bool: boolean`, `priority: integer` | `boolean` | Registers a persistent boolean toggle inside `tab_id` (user edits save to `menu_settings.json` and trigger `on_menu_action`). |
| `host.register_menu_slider(tab_id, item_id, label, default, min, max, step, priority)` | `tab_id, item_id, label: string`, `default, min, max, step: number`, `priority: integer` | `boolean` | Registers a persistent numeric slider inside `tab_id`. |
| `host.register_menu_action(tab_id, item_id, label, priority)` | `tab_id, item_id, label: string`, `priority: integer` | `boolean` | Registers a clickable button inside `tab_id` (triggers `on_menu_action(ev)` with `ev.param_hash == host.intern(item_id)`). |
| `host.get_menu_toggle(item_id)` | `item_id: string` | `boolean \| nil` | Reads the live boolean state of a registered toggle item from `MenuHost`. |
| `host.get_menu_slider(item_id)` | `item_id: string` | `number \| nil` | Reads the live numeric value of a registered slider item from `MenuHost`. |
| `host.get_menu_choice(item_id)` | `item_id: string` | `integer \| nil` | Reads the live 0-based selected index of a registered choice item from `MenuHost`. |
| `host.register_hotkey(action_id, label, vk_code, modifiers?, allow_conflict?)` | `action_id, label: string`, `vk_code: integer`, `modifiers?: string[]`, `allow_conflict?: boolean` | `boolean` | Registers a conflict-arbitrated Windows Virtual-Key binding (`modifiers` entries: `"shift"`, `"ctrl"`, `"alt"`). Fires `on_hotkey(ev)` with `ev.param_hash == host.intern(action_id)`. |

---

## 3. Scene Control & Catalog Queries

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.query_scenes(filter?)` | `filter?: { tags?, exclude_tags?, min_roles?, max_roles?, anchor? }` | `SceneCatalogEntry[]` | Dynamically discovers scenes across all installed packs (so your plugin works with *any* community animation pack without hardcoding pack IDs!). Each entry has `{ id, hash, pack_id, display_name, role_count, tags, allowed_anchors }`. |
| `host.queue_trigger_scene(scene_id, actors, anchor?)` | `scene_id: string`, `actors: integer \| integer[]` (1..8), `anchor?: string` | `boolean` | Starts a single- or multi-actor choreographed scene by ID (e.g., `"acme.pack:wall_pin"`). Automatically runs Stage 1 approach, IK, and clean teardown. |
| `host.queue_abort_scene(scene_handle)` | `scene_handle: integer` | `boolean` | Cleanly aborts an active scene, restoring outfits, collisions, AI locks, and cameras. |
| `host.set_scene_intensity(scene_handle, intensity)` | `scene_handle: integer`, `intensity: number` | `boolean` | Smoothly scales active scene intensity (drives additive facial expressions and pacing curves). |
| `host.direct_touch_grab(scene_handle, actor_handle, bone_name, x, y, z, stiffness_scale?)` | `scene_handle: integer`, `actor_handle: integer`, `bone_name: string`, `x, y, z: number`, `stiffness_scale?: number` | `boolean` | Pulls an actor bone toward `[x, y, z]` via the physics-coupled Direct Touch admittance ODE. |
| `host.direct_touch_release(scene_handle, actor_handle, bone_name)` | `scene_handle: integer`, `actor_handle: integer`, `bone_name: string` | `boolean` | Releases an active Direct Touch grab so the bone smoothly damps back to rest pose. |
| `host.direct_touch_impulse(scene_handle, actor_handle, bone_name, ix, iy, iz)` | `scene_handle: integer`, `actor_handle: integer`, `bone_name: string`, `ix, iy, iz: number` | `boolean` | Injects a bounded linear impulse (`N*s`) via Direct Touch, triggering Euphoria compliance above threshold. |
| `host.upsert_tether(scene_handle, tether_id, actor_handle, bone_name, ax, ay, az, max_length_m, compliance?, unilateral?, rope_slot?)` | `scene_handle: integer`, `tether_id: integer`, `actor_handle: integer`, `bone_name: string`, `ax, ay, az, max_length_m: number` | `boolean` | Creates or updates an XPBD distance tether constraining `bone_name` to `[ax, ay, az]`. |
| `host.remove_tether(scene_handle, tether_id)` | `scene_handle: integer`, `tether_id: integer` | `boolean` | Removes an active XPBD tether constraint by ID. |
| `host.get_environment()` | — | `{ weather_hash, precipitation, wetness, time_of_day_sec, ambient_light, interior_id, ground_material_hash }` | Reads live weather, precipitation/wetness, time-of-day, lighting, interior, and ground surface telemetry (`VS4`). |
| `host.trigger_euphoria(actor_handle, preset_str, duration_ms, stiffness?)` | `actor_handle: integer`, `preset_str: string`, `duration_ms: integer`, `stiffness?: number` | `boolean` | Triggers a NaturalMotion / Euphoria stiffness preset (`1..=30000` ms, `stiffness` default `0.45`). |
| `host.apply_actor_impulse(actor_handle, ix, iy, iz, bone_name?)` | `actor_handle: integer`, `ix, iy, iz: number`, `bone_name?: string` | `boolean` | Applies a safety-clamped (`<= 120 N*s`) linear impulse to an actor or specific bone. |
| `host.set_wanted_level(level)` | `level: integer` (`0..=6`) | `boolean` | Requests escalating or clearing the active RAGE police wanted level (`0..=6`). |
| `host.emit_shocking_event(event_type_str, x, y, z, radius_m, source_actor?)` | `event_type_str: string`, `x, y, z, radius_m: number`, `source_actor?: integer` | `boolean` | Emits a composable shocking/awareness event at `[x, y, z]` (`radius_m in 0..=250`). |
| `host.instruct_ped_reaction(actor_handle, reaction_str, target_actor?)` | `actor_handle: integer`, `reaction_str: string`, `target_actor?: integer` | `boolean` | Instructs an NPC to enter a named reaction (`"flee"`, `"investigate"`, `"dialogue"`, `"calm"`). |
| `host.get_world_reputation()` | — | `integer` | Returns the live player / world reputation (Honor) score (`-320..=320`). |
| `host.adjust_world_reputation(delta)` | `delta: integer` (`-1000..=1000`, non-zero) | `boolean` | Adjusts the live player / world reputation (Honor) score. |
| `host.submit_scene_input(scene_handle, role, action)` | `scene_handle: integer`, `role: string`, `action: string` | `boolean` | Submits a branch/window action (e.g., `"melee_counter"`, `"escalate"`, `"break_free"`) matching an active scene edge or `branch_input` window. |
| `host.jump_to_node(scene_handle, node_id, opts?)` | `scene_handle: integer`, `node_id: string`, `opts?: { match_mode?: "none" \| "best_pose" \| "match_phase" }` | `boolean` | Transitions an active scene directly to a specific node ID with crossfade blending and optional entry pose/phase matching. |
| `host.set_scene_phase_warp(scene_handle, profile)` | `scene_handle: integer`, `profile: "linear" \| "snap_apex" \| "heavy_impact" \| "beat_synced" \| 0..3` | `boolean` | Sets the phase-warp cadence profile for an active scene. |
| `host.get_contact_telemetry(scene_handle, socket_id)` | `scene_handle: integer`, `socket_id: string` | `{ depth_m, normalized_depth, radial_offset_x, radial_offset_z, radial_strain, axial_velocity_mps, entry_contact } \| nil` | Returns frame-level corridor contact telemetry for a scene socket, or `nil` if unavailable. |
| `host.set_spring_bone_scale(scene_handle, scale)` | `scene_handle: integer`, `scale: number` (`>= 0.0`) | `boolean` | Scales spring-bone secondary motion amplitude for an active scene. |
| `host.set_garment_state(actor, slot, state)` | `actor: integer`, `slot: string \| 0..10`, `state: string \| 0..3` | `boolean` | Stages a deferred garment slot state transition (`"worn"`, `"open"`, `"displaced"`, `"removed"`) and triggers `on_garment_state_changed`. Returns `false` and stages nothing when the live backend lacks `garment_state`. |
| `host.get_garment_state(actor, slot)` | `actor: integer`, `slot: string \| 0..10` | `string \| nil` | Returns the last tracked garment state string (`"worn"`, `"open"`, `"displaced"`, `"removed"`) or `nil`. |
| `host.play_clip(actor_handle, clip_ref, opts?)` | `actor_handle: integer`, `clip_ref: string`, `opts?: { looping?, rate?, blend_in_sec?, blend_out_sec?, bone_mask?, additive?, duration_sec? }` | `boolean` | Plays a standalone `.bclip` or native `dict:clip` directly on `actor_handle` with zero `manifest.toml` boilerplate. Returns `false` and stages nothing when the live backend lacks the capability the clip needs (`skeleton_pose` or `game_commands`). |
| `host.stop_clip(actor_handle, blend_out_sec?)` | `actor_handle: integer`, `blend_out_sec?: number` | `boolean` | Stops the active direct clip playing on `actor_handle` (`0` = immediate). |
| `host.is_playing_clip(actor_handle, clip_filter?)` | `actor_handle: integer`, `clip_filter?: string` | `boolean` | Returns `true` if a direct clip (matching `clip_filter` if given) is currently playing on `actor_handle`. |

---

## 4. World, Actors, Vehicles & Meters

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.get_player()` | *(none)* | `integer \| nil` | Returns the player's opaque 64-bit `EntityHandle`. |
| `host.get_lock_on_target()` | *(none)* | `integer \| nil` | Returns the NPC the player is currently focusing/targeting (L2 lock-on). |
| `host.get_wanted_level()` | *(none)* | `integer` (`0..=5`) | Returns the player's current police wanted level. |
| `host.query_actor(actor_handle)` | `actor_handle: integer` | `ActorQueryResult \| nil` | Returns `{ actor_handle, health_norm, stamina_norm, in_scene, flags, region_hash, pos = { x, y, z } }`. `flags` bitmask: `1=IS_PLAYER`, `2=IN_COMBAT`, `4=RAGDOLL`, `8=IN_VEHICLE`, `16=DEAD`, `32=DOWNED`, `64=MASKED`, `128=LETHAL_PENDING`. |
| `host.find_nearby_actors(x, y, z, radius_m)` | `x, y, z, radius_m: number` | `NearbyActorResult[]` | Returns up to **64** actors within `radius_m`, sorted closest-first. Each row has `{ actor_handle, dist_m, health_norm, stamina_norm, in_scene, flags, pos }`. |
| `host.get_custom_meter(actor_handle, key)` | `actor_handle: integer`, `key: string` | `number \| nil` | Reads any `backlot-cast` custom meter (persisted across saves for Promoted/VIP actors). |
| `host.set_custom_meter(actor_handle, key, value, decay?, min?, max?)` | `actor_handle: integer`, `key: string`, `value: number`, `decay?: number`, `min?: number`, `max?: number` | `boolean` | Creates or updates a custom meter (`decay` defaults to `0.0`, `min = 0.0`, `max = 1.0`). Great for composure, stamina, warmth, intoxication, mana, or trust gauges. |
| `host.get_core_meter(actor_handle, meter)` | `actor_handle: integer`, `meter: "health" \| "stamina" \| "comfort" \| "stress" \| "engagement" \| 0..4` | `number \| nil` | Reads a normalized core meter (`0.0..=1.0`) for `actor_handle`, or `nil` if absent. |
| `host.get_vehicles()` | *(none)* | `VehicleQueryResult[]` | Lists vehicles in the current snapshot: `{ handle, model_hash, class_hash, seat_count, occupant_count, x, y, z, engine_running, locked }`. |
| `host.get_game_clock()` | *(none)* | `number` | Continuous in-game clock in seconds (survives save/load and advances across sleep/time-skips). |
| `host.get_delta_sec()` | *(none)* | `number` | Returns the current tick's elapsed simulation delta in seconds (framerate-independent timing helper; also available as `ev.delta_sec` / `ev.delta_ms`). |
| `host.get_world_tick()` | *(none)* | `integer` | Returns the current simulation world tick (`u64` bitcast to `i64`). |

---

## 5. Tags, Distributions, Wearables, Police BOLO & Layer Traces

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.add_status_tag(actor_handle, tag, duration_sec?)` | `actor_handle: integer`, `tag: string`, `duration_sec?: number` | `boolean` | Adds a canonical tag to an actor (`nil` duration = permanent until removed). Tags automatically feed `[[anim_layers]]` and scene edge conditions! |
| `host.remove_status_tag(actor_handle, tag)` | `actor_handle: integer`, `tag: string` | `boolean` | Removes an active status tag. |
| `host.get_entity_tags(actor_handle)` | `actor_handle: integer` | `EntityTagEntry[]` | Returns all active tags on an actor with provenance: `{ tag, pack_id, rule_id }` (covering both `[[distributions]]` and `add_status_tag`). |
| `host.has_entity_tag(actor_handle, tag)` | `actor_handle: integer`, `tag: string` | `boolean` | Fast O(N) membership check for a specific entity/status tag. |
| `host.get_wearables(actor_handle)` | `actor_handle: integer` | `WearablesResult \| nil` | Returns `{ bits, hat, glasses, mask, jacket, gloves, bag, exposed_torso, exposed_lower, uniform, outfit_hash, bolo_match }`. |
| `host.set_wearable(actor_handle, wearable_name, equipped, prop_hash?)` | `actor_handle: integer`, `wearable_name: string`, `equipped: boolean`, `prop_hash?: integer` | `boolean` | Runtime toggle for `"hat"`, `"glasses"`, `"mask"`, `"jacket"`, `"gloves"`, `"bag"`, `"exposed_torso"`, `"exposed_lower"`, `"uniform"`. Removing described items immediately reduces police BOLO recognition. |
| `host.get_police_bolo(actor_opt?)` | `actor_opt?: integer` | `PoliceBoloResult` | Returns `{ active, described_wearables, recognition_confidence, match_score }` for `actor_opt` (defaults to the player). |
| `host.trace_anim_layers(actor_handle)` | `actor_handle: integer` | `AnimLayerTraceEntry[]` | Debugging superpower: returns `{ pack_id, layer_id, slot, priority, matched, selected, reason }` explaining exactly why every `[[anim_layers]]` rule won or lost on this actor. |

---

## 6. Living-World Guardrails (Leases, Consequences, Pacify, VIPs & Timers)

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.acquire_lease(actor, scope, priority?, ttl_sec?, emergency_mask?)` | `actor: integer`, `scope: string \| 0..5`, `priority?: integer`, `ttl_sec?: number`, `emergency_mask?: integer` | `boolean` | Claims exclusive control of a channel in `EntityLeaseRegistry` (`"observe_only"`, `"gaze_and_speech"`, `"upper_body_gesture"`, `"full_body_scene"`, `"vehicle_seat"`, `"appearance"`). Default `emergency_mask = 0b101101` auto-releases on dead/ragdoll/combat/despawned. |
| `host.release_leases()` | *(none)* | `boolean` | Releases all active leases owned by this plugin. |
| `host.propose_consequence(target, category, consequence, priority, weight, handoff_scene?)` | `target: integer`, `category, consequence: string`, `priority: integer`, `weight: number`, `handoff_scene?: string` | `boolean` | Submits a candidate outcome to `ConsequenceRegistry` (e.g., inside `on_pre_death`). Highest priority tier wins, then weighted random selection picks the winner and dispatches `on_consequence_resolve` / `on_handoff`. |
| `host.set_lethal_interception(actor, enabled, floor_norm?)` | `actor: integer`, `enabled: boolean`, `floor_norm?: number` | `boolean` | Arms pre-death defeat interception (`floor_norm` defaults to `0.05`). When `actor` reaches the floor, `on_pre_death(ev)` fires instead of instant death. |
| `host.set_pacified(actor_a, actor_b, pacified, clear_combat?)` | `actor_a, actor_b: integer`, `pacified: boolean`, `clear_combat?: boolean` | `boolean` | Mutually stops two actors from attacking each other (`clear_combat` defaults to `true`), preventing infinite AI re-aggro loops after defeat, surrender, or defusal. |
| `host.promote_actor_vip(actor, alias?)` | `actor: integer`, `alias?: string` | `boolean` | Promotes an NPC to `ActorTier::Vip`, exempting their meters, tags, timers, and relationships from LRU eviction in save sidecars. |
| `host.set_game_timer(actor, key, delay_game_sec, repeat_sec?)` | `actor: integer`, `key: string`, `delay_game_sec: number`, `repeat_sec?: number` | `boolean` | Schedules a persistent in-game clock timer that survives save/load and fires `on_game_timer(ev)` (`ev.param_hash == host.intern(key)`) even across multi-hour sleep/time-skips. |

---

## 6B. Spatial Audio, Virtual Radio, Per-Mod Settings/Storage & Dev Console (Phase 3)

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.play_audio(path_or_id, opts?)` | `path_or_id: string`, `opts?: { actor_handle?, bone?, pos?, volume?, pitch?, looping?, bus?, lipsync? }` | `integer` | Stages playback via the off-thread 3D mixer (`[[audio_overrides]]`, VFS virtual paths, or pack/plugin `.wav`/Ogg). Setting `lipsync = true` drives real-time `FACIAL_*` viseme overrides. |
| `host.stop_audio(voice_id)` | `voice_id: integer` | `boolean` | Stops an active audio voice returned by `host.play_audio`. |
| `host.set_radio_station(station_id?)` | `station_id?: string \| nil` | `boolean` | Tunes the custom virtual radio station (pass `nil` or `""` to turn off). |
| `host.setting_get(key)` | `key: string` | `bool \| num \| string \| nil` | Reads a typed setting from per-mod `settings.toml` (also exposed as `settings.get`). |
| `host.setting_set(key, value)` | `key: string`, `value: bool \| num \| string \| nil` | `boolean` | Sets or removes (`nil`) a typed key in per-mod `settings.toml` (also exposed as `settings.set`). |
| `host.setting_save()` | *(none)* | `boolean` | Atomically saves per-mod `settings.toml` under `%LOCALAPPDATA%\Backlot\user\mods\<id>\` (also exposed as `settings.save`). |
| `host.read_mod_file(rel_path)` | `rel_path: string` | `string \| nil` | Safely reads UTF-8 text under `<mod_storage>/files/` (`..` traversal rejected). |
| `host.write_mod_file(rel_path, content)` | `rel_path: string`, `content: string` | `boolean` | Atomically writes UTF-8 text (max 1 MiB) under `<mod_storage>/files/` (`..` traversal rejected). |
| `host.console_print(msg, level?)` | `msg: string`, `level?: string` | `boolean` | Prints a line to the in-game developer console (`m.console`). |
| `host.register_console_command(name, help_text?)` | `name: string`, `help_text?: string` | `boolean` | Registers a custom command tab-completable in the dev console (`m.command`; dispatches `"backlot:console_cmd:<name>"` on `on_custom_event`). |
| `host.ask_text(prompt_id, title, opts?)` | `prompt_id, title: string`, `opts?: { placeholder?, initial_value?, max_len? }` | `boolean` | Enqueues a free-text input modal (`m.ask_text`; submitting emits `"backlot:text_prompt_submitted"` on `on_custom_event`). |
| `host.get_text_prompt_result(prompt_id)` | `prompt_id: string` | `string \| nil` | Reads the latest accepted text submitted for `prompt_id`. |

**Shorthand Globals:** `settings = { get, set, save }` and `m = { console, command, ask_text }` mirror the corresponding `host.*` functions directly.

---

## 6C. Hook Callbacks Not Covered by a Recipe

A hook is a global function with the hook's name; define it and the sandbox calls it with `ev` (see **Tick Epoch Guard** above). There are `27` hooks. The cookbook below shows the common ones in use; these seven appear in no recipe, so they are documented here. The full list with ids is in [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) and [`docs/llms-full.txt`](/llms-full.txt).

The last column says what the runtime does today. It was read from the dispatch code in `crates/backlot-runtime/src/lib.rs` and the live backend, and uses the status labels defined in [`ROADMAP.md`](/contributing/roadmap/#status-labels). No hook has been verified in the running game.

| Callback (`HookKind` id) | When it fires | `ev` payload | In the game today |
| :--- | :--- | :--- | :--- |
| `on_input_override(ev)` (`2`) | Reserved for intercepting a player input action. The runtime tick has no dispatch site for it; it runs only when an embedder dispatches the hook directly through `RuntimeHost::dispatch_hook`, as tests do. | Whatever the dispatcher passes. By convention `ev.param_hash` is the input action hash. | Never fires. |
| `on_l2_prompt(ev)` (`4`) | Once each time the player's lock-on / interaction focus target changes, including the change to "no target". Prompt pagination returns to the first page at the same moment. | `ev.actor_handle` is the newly focused actor, or `0` when focus was lost. `ev.scene_handle` and `ev.param_hash` are `0`. | wired-but-unverified: the live snapshot fills the focus target. |
| `on_witness_alert(ev)` (`9`) | When the 1 Hz cast simulation reports that a bystander saw an actor in an active scene that carries a witness tag. The witness must have line of sight, be within `30 m`, not be a participant in the scene, and not be the player, dead, downed or ragdolled. The same witness, subject and tag are not reported again for `10 s`. | `ev.scene_handle` is the **witness** actor handle (this hook reuses the field; it is not a scene id). `ev.actor_handle` is the subject actor handle. `ev.param_hash` is the witness tag hash. | offline-only: the live snapshot never supplies witness records, so it fires on the mock bridge only. |
| `on_entity_created(ev)` (`22`) | On a tick where an actor handle is in the world snapshot and was not in the previous one. Dispatched only while at least one plugin listens; actors that appeared before then are not replayed. | `ev.actor_handle` is the new actor. `ev.param_hash` is its archetype (model) hash. `ev.scene_handle` is `0`. | wired-but-unverified |
| `on_entity_removed(ev)` (`23`) | On a tick where an actor handle from the previous snapshot is no longer present. | `ev.actor_handle` is the removed actor. `ev.param_hash` and `ev.scene_handle` are `0`. | wired-but-unverified |
| `on_physical_impact(ev)` (`25`) | Reserved since C-ABI v0.10 for actor contact / bump impacts. A plugin can register it, but the runtime has no dispatch site. | Not defined yet. | Never fires. |
| `on_world_event(ev)` (`26`) | Reserved since C-ABI v0.10 for world, witness, law and atmosphere events. A plugin can register it, but the runtime has no dispatch site. | Not defined yet. | Never fires. |

---

## 7. Genre Cookbook: "Which Primitive Should I Use?"

Every recipe below uses **only APIs shipped in SDK v0.12 today** and passes `backlot-cli conformance`.

### Recipe 1: Dynamic Pack-Agnostic Scene Trigger (Social, Choreographed, or Combat)
*Never hardcode another author's pack ID—query installed packs by tags and anchor so any compatible pack works automatically.*

```lua
local PROMPT_ID = "my_mod:greet_or_interact"
local PROMPT_HASH = host.intern(PROMPT_ID)

host.register_prompt(PROMPT_ID, "", "Interact", "INPUT_CONTEXT", 50)

function on_prompt_selected(ev)
    if ev.param_hash ~= PROMPT_HASH then
        return "pass_through"
    end
    local player = host.get_player()
    local target = host.get_lock_on_target()
    if not player or not target then
        return "pass_through"
    end

    local matches = host.query_scenes({
        tags = { "social" },
        exclude_tags = { "combat" },
        min_roles = 2,
        max_roles = 2,
        anchor = "open_ground",
    })
    if #matches > 0 then
        host.queue_trigger_scene(matches[1].id, { player, target }, "open_ground")
        return "handled"
    end
    return "pass_through"
end
```

### Recipe 2: Defeat / Surrender Handoff Without Mod Conflicts
*Multiple defeat, arrest, and robbery mods can coexist cleanly using `set_lethal_interception` + `propose_consequence` + `set_pacified`.*

```lua
local CONSEQ_MUG = host.intern("street_mug_handoff")

function on_tick_1hz(ev)
    local player = host.get_player()
    if player then
        host.set_lethal_interception(player, true, 0.05)
    end
    return "pass_through"
end

function on_pre_death(ev)
    -- Propose a priority-10 outcome; other mods can compete cleanly without hardcoding overrides.
    host.propose_consequence(
        ev.actor_handle,
        "defeat",
        "street_mug_handoff",
        10,
        1.0,
        "my_pack:street_surrender"
    )
    return "pass_through"
end

function on_consequence_resolve(ev)
    if ev.param_hash == CONSEQ_MUG then
        local p = host.query_actor(ev.actor_handle)
        if p then
            local nearby = host.find_nearby_actors(p.pos.x, p.pos.y, p.pos.z, 8.0)
            for i = 1, #nearby do
                local other = nearby[i].actor_handle
                if other ~= ev.actor_handle then
                    host.set_pacified(ev.actor_handle, other, true, true)
                end
            end
        end
        return "handled"
    end
    return "pass_through"
end
```

### Recipe 3: Survival / Status Effect Driven by Custom Meters + `[[anim_layers]]`
*Combine `set_custom_meter` (automatic decay), `add_status_tag`, and a `manifest.toml` `[[anim_layers]]` rule so injured or exhausted actors automatically limp/shiver without fighting active scenes.*

```lua
function on_tick_1hz(ev)
    local player = host.get_player()
    if not player then return "pass_through" end

    local fatigue = host.get_custom_meter(player, "survival:fatigue") or 0.0
    -- Increase fatigue slightly; negative decay_opt means passive drain when idle
    local next_fatigue = math.min(1.0, fatigue + 0.01)
    host.set_custom_meter(player, "survival:fatigue", next_fatigue, 0.0, 0.0, 1.0)
    host.set_hud_meter("hud:fatigue", "survival:fatigue", "Fatigue", next_fatigue, next_fatigue > 0.25)

    if next_fatigue >= 0.75 then
        -- Any [[anim_layers]] rule matching has_tag = "state:exhausted" activates automatically!
        host.add_status_tag(player, "state:exhausted", 5.0)
    else
        host.remove_status_tag(player, "state:exhausted")
    end
    return "pass_through"
end
```

### Recipe 4: Disguise / Police BOLO Evasion via Wearables + Hotkey
*Use `get_police_bolo`, `get_wearables`, and `set_wearable` so ditching a described hat/mask/jacket drops police recognition.*

```lua
local ACTION_DROP_DISGUISE = "disguise:drop_heat"
local ACTION_HASH = host.intern(ACTION_DROP_DISGUISE)

host.register_hotkey(ACTION_DROP_DISGUISE, "Drop BOLO Hat & Mask", 0x4B, { "ctrl" }, false) -- Ctrl+K

function on_hotkey(ev)
    if ev.param_hash ~= ACTION_HASH then return "pass_through" end
    local player = host.get_player()
    if not player then return "pass_through" end

    local bolo = host.get_police_bolo(player)
    local wear = host.get_wearables(player)
    if bolo.active and wear then
        if wear.mask then host.set_wearable(player, "mask", false) end
        if wear.hat then host.set_wearable(player, "hat", false) end
        if wear.jacket then host.set_wearable(player, "jacket", false) end
        return "handled"
    end
    return "pass_through"
end
```

### Recipe 5: Persistent VIP Companion + Multi-Day In-Game Timer
*Promote a memorable NPC to VIP so their profile never evicts, store custom state in cosave, and schedule an in-game clock callback that survives save/load and sleep time-skips.*

```lua
local TIMER_CHECKIN = "companion:daily_checkin"
local TIMER_HASH = host.intern(TIMER_CHECKIN)

function on_scene_end(ev)
    if ev.actor_handle ~= 0 and ev.actor_handle ~= host.get_player() then
        host.promote_actor_vip(ev.actor_handle, "alley_contact")
        host.set_game_timer(ev.actor_handle, TIMER_CHECKIN, 86400.0, 86400.0) -- every 24h in-game
        host.set_save_data("last_vip_seen", tostring(host.get_game_clock()))
    end
    return "pass_through"
end

function on_game_timer(ev)
    if ev.param_hash == TIMER_HASH then
        host.add_status_tag(ev.actor_handle, "vip:wants_to_meet", 7200.0)
        return "handled"
    end
    return "pass_through"
end
```

### Recipe 6: Responsive 20 Hz Simulation Logic (`on_tick_sim` + `ev.delta_sec`)
*Use `on_tick_sim` (fixed 20 Hz, `10,000` instruction budget) for responsive cooldowns, stamina regen, or smooth scene intensity ramping—keeping heavy ambient loops on `on_tick_1hz`. If you ever need true per-frame `on_frame` (`3,000` budget), opt in via `capabilities = ["on_frame"]` in `plugin.toml`.*

```lua
local active_scene = 0
local smoothed_intensity = 0.25

function on_scene_start(ev)
    active_scene = ev.scene_handle
    return "pass_through"
end

function on_scene_end(ev)
    if ev.scene_handle == active_scene then
        active_scene = 0
    end
    return "pass_through"
end

function on_tick_sim(ev)
    if active_scene == 0 then
        return "pass_through"
    end
    -- Framerate-independent ramp using ev.delta_sec (or host.get_delta_sec())
    local dt = ev.delta_sec
    if dt <= 0.0 then dt = host.get_delta_sec() end
    smoothed_intensity = math.min(1.0, smoothed_intensity + dt * 0.15)
    host.set_scene_intensity(active_scene, smoothed_intensity)
    return "pass_through"
end
```

### Recipe 7: Dynamic Melee / Grappling (Corridor + Inertializer + Euphoria Handoff)
*Use `host.get_contact_telemetry` to drive melee clinch pressure, `host.set_spring_bone_scale` for impact recoil, and `host.propose_consequence` when a grapple breaks into a Euphoria/ragdoll handoff.*

```lua
local clinch_scene = 0

function on_scene_start(ev)
    clinch_scene = ev.scene_handle
    host.set_spring_bone_scale(clinch_scene, 1.25)
    return "pass_through"
end

function on_tick_sim(ev)
    if clinch_scene == 0 then return "pass_through" end
    local tel = host.get_contact_telemetry(clinch_scene, "grapple_chest")
    if tel and tel.radial_strain > 0.75 then
        host.submit_scene_input(clinch_scene, "defender", "break_free")
    end
    return "pass_through"
end

function on_consequence_resolve(ev)
    if ev.actor_handle ~= 0 then
        host.propose_consequence(ev.actor_handle, "melee", "euphoria_shove", 20, 1.0, nil)
    end
    return "pass_through"
end

function on_scene_end(ev)
    if ev.scene_handle == clinch_scene then clinch_scene = 0 end
    return "pass_through"
end
```

### Recipe 8: Close-Contact / Adult Interaction (Corridor + Phase Warp + Garment State + Snapshot/Restore)
*Combine `host.set_scene_phase_warp`, `host.get_contact_telemetry`, `host.jump_to_node` (`match_mode = "match_phase"`), and `host.set_garment_state` with clean garment restore on `on_scene_end`.*

```lua
local contact_scene = 0
local saved_top_state = "worn"

function on_scene_start(ev)
    contact_scene = ev.scene_handle
    local player = host.get_player()
    if player then
        saved_top_state = host.get_garment_state(player, "top") or "worn"
        host.set_save_data("prev_top_state", saved_top_state)
        host.set_garment_state(player, "top", "open")
    end
    host.set_scene_phase_warp(contact_scene, "snap_apex")
    return "pass_through"
end

function on_tick_sim(ev)
    if contact_scene == 0 then return "pass_through" end
    local tel = host.get_contact_telemetry(contact_scene, "main")
    if tel and tel.entry_contact and tel.normalized_depth > 0.85 then
        host.jump_to_node(contact_scene, "climax_loop", { match_mode = "match_phase" })
    end
    return "pass_through"
end

function on_garment_state_changed(ev)
    if ev.actor_handle ~= 0 then
        host.emit_event("wardrobe_updated", ev.actor_handle, ev.param_hash)
    end
    return "pass_through"
end

function on_scene_end(ev)
    if ev.scene_handle == contact_scene then
        local player = host.get_player()
        if player then
            local restore = host.get_save_data("prev_top_state") or saved_top_state
            host.set_garment_state(player, "top", restore)
        end
        contact_scene = 0
    end
    return "pass_through"
end
```

### Recipe 9: Body / Wardrobe Override Pack Integration
*Inspect live `[[anim_layers]]` traces (`host.trace_anim_layers`), wearables (`host.get_wearables`), and garment states (`host.get_garment_state`) alongside zero-code override packs (see [`body-wardrobe-override-guide.md`](/animators/body-wardrobe-override-guide/)).*

```lua
function on_tick_1hz(ev)
    local player = host.get_player()
    if not player then return "pass_through" end

    local traces = host.trace_anim_layers(player)
    local wear = host.get_wearables(player)
    if wear and wear.bolo_match > 0.8 then
        host.set_garment_state(player, "outerwear", "removed")
    end
    if #traces > 0 and traces[1].selected then
        host.set_save_data("active_body_layer", traces[1].layer_id)
    end
    return "pass_through"
end
```

### Recipe 10: Far-Actor Rendezvous + Approach Fallback (`on_approach_failed`)
*Handle `on_approach_failed(ev)` when a far-actor Stage 1 approach times out or is blocked by geometry, emitting a clean fallback event and aborting the stalled scene.*

```lua
local RENDEZVOUS_PROMPT = host.intern("my_mod:rendezvous")

function on_prompt_selected(ev)
    if ev.param_hash ~= RENDEZVOUS_PROMPT then return "pass_through" end
    local player = host.get_player()
    local target = host.get_lock_on_target()
    if player and target then
        host.queue_trigger_scene("acme.social:greet", { player, target }, "open_ground")
        return "handled"
    end
    return "pass_through"
end

function on_approach_failed(ev)
    if ev.scene_handle ~= 0 then
        host.emit_event("approach_fallback", ev.actor_handle, ev.param_hash)
        host.queue_abort_scene(ev.scene_handle)
    end
    return "handled"
end
```

### Recipe 11: Native Hold Prompt + Live MCM Settings + Custom Event Injection
*Combine `host.register_native_prompt` (`"hold"` mode attached to the lock-on NPC), live MCM menu getters (`host.get_menu_toggle`, `host.get_menu_slider`), and `host.inject_game_event`.*

```lua
local PROMPT_GREET = "alerts:greet_npc"
local PROMPT_GREET_HASH = host.intern(PROMPT_GREET)

function on_tick_1hz(ev)
    local enabled = host.get_menu_toggle("alerts:enabled")
    if enabled == nil then enabled = true end
    local target = host.get_lock_on_target()
    if enabled and target then
        host.register_native_prompt(PROMPT_GREET, "Say Hello", {
            input_hint = "INPUT_CONTEXT",
            mode = "hold",
            hold_ms = 500,
            target_entity = target,
            priority = 60,
        })
    else
        host.remove_prompt(PROMPT_GREET)
    end
    return "pass_through"
end

function on_prompt_selected(ev)
    if ev.param_hash ~= PROMPT_GREET_HASH then return "pass_through" end
    local player = host.get_player()
    local target = host.get_lock_on_target()
    local radius = host.get_menu_slider("alerts:radius") or 20.0
    if player and target then
        host.inject_game_event("EVENT_SHOCKING_VISIBLE_WEAPON", {
            source_actor = player,
            target_actor = target,
            radius_m = radius,
        })
        return "handled"
    end
    return "pass_through"
end
```

---

## 8. Verify Every Lua Plugin Before Launching the Game

Run the Backlot conformance suite locally (or let your AI coding agent run it with `--format json`):

```bash
cargo run -p backlot-cli -- conformance path/to/your-plugin/plugin.lua --format json
```