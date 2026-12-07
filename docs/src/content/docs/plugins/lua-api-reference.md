---
title: "Lua 5.4 API Reference"
description: "Complete per-function Lua 5.4 host.* API reference (93 functions) and sandbox rules."
---

> **SDK Version:** `v0.12` (93 `host.*` APIs · 27 hooks) · **Runtime:** Hardened Lua 5.4 (`mlua`) · **IDE Autocomplete:** [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua)
>
> Looking for copy-pasteable examples? See the **[Lua 5.4 Modder Cookbook](/plugins/lua-cookbook/)** (`14` CI-tested genre recipes).  
> Looking for C-ABI v0.12 / C++17 / Rust bindings, `plugin.toml` / `menu.toml`, or storage tradeoffs? See the [Plugin SDK Guide](/plugins/plugin-sdk-guide/).  
> Looking for zero-code body/wardrobe override packs & `.bsdf` baking? See [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/).

---

## Quick Setup for IDE Autocomplete (VS Code / Cursor / Neovim)

Install the **Lua Language Server (LuaLS)** extension and drop [`types/backlot.lua`](https://github.com/fallenclocks/backlot/blob/main/types/backlot.lua) into your plugin workspace (or point `Lua.workspace.library` at Backlot's `types/` folder). Every `host.*` function, return table field, and `on_*` callback immediately gets inline docs, autocomplete, and type checks.

---

## Sandbox & Staging Rules at a Glance

* **Available stdlibs:** `table`, `string` *(excluding pattern functions `find`/`match`/`gmatch`/`gsub`)*, `utf8`, `math`.
* **Disabled globals:** `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`, `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, `warn`, plus `__gc` / `__close` metamethods. Use `host.import("rel/file.lua")` for multi-file plugins.
* **Working without `pcall` and `string.match`:** Use `host.intern` hashes for exact ID/topic comparisons, `string.sub` / `string.byte` / `string.lower` for plain string slicing, and `if x then ... end` checks instead of `pcall`. (If a runtime error occurs, Backlot's circuit breaker catches it cleanly and rolls back staged actions.)
* **Budgets & Caps:** `4 MiB` Lua heap limit · per-tier instruction budgets (**`50,000`** for `on_tick_1hz` & event hooks, **`10,000`** for 20 Hz `on_tick_sim`, **`3,000`** for opt-in `on_frame` requiring `capabilities = ["on_frame"]` in `plugin.toml`) · `64` staged actions per callback (`MAX_STAGED_ACTIONS`) · `1,024` bytes max key length (`MAX_INTERN_KEY_LEN`) · `4,096` bytes max cosave value.
* **Transactional Rollback:** All mutating/UI calls (`queue_trigger_scene`, `set_custom_meter`, `register_*`, `acquire_lease`, etc.) are **staged** and only committed if the chunk or hook returns cleanly without error or budget exhaustion.
* **Hook Return Values:** Return `"handled"` to stop lower-priority plugins from receiving the event, or `"pass_through"` (or `nil`) to continue propagation. Pre-resolution mutable event hooks (`on_actor_damaged`, `on_melee_impact`, `on_weapon_fired`, `on_shocking_event`) also accept `"allow"`, `"modify"`, or `"cancel"` (or a field-override table — see [Mutable Event Interception](#mutable-event-interception-fields--verdicts)).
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
| `host.get_save_data(key)` | `key: string` | `string \| nil` | Reads a string from this plugin's isolated namespace in the current save slot's `GTASIM1` sidecar file. *(Offline-only live today: the in-game session does not write or load `GTASIM1` sidecars yet, so saved values last until game exit; for disk persistence today, use `host.setting_get` / `host.write_mod_file`.)* |
| `host.set_save_data(key, value)` | `key: string`, `value: string` (`<= 4096 B`) | `boolean` | Stores a string in this plugin's `GTASIM1` cosave namespace (up to 256 keys per plugin; `false` on empty key or oversized value). *(Offline-only live today: lasts only for the current process until sidecar save/load is wired.)* |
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
| `host.get_environment()` | — | `{ weather_hash, precipitation, wetness, time_of_day_sec, ambient_light, interior_id, ground_material_hash }` | Reads weather, wetness, time-of-day, lighting, interior, and ground surface telemetry (`VS4`, see [RAGE World Primitives SDK](/plugins/rage-world-primitives-sdk/)). *(Offline-only live today: never populated by live capture.)* |
| `host.trigger_euphoria(actor_handle, preset_str, duration_ms, stiffness?)` | `actor_handle: integer`, `preset_str: string`, `duration_ms: integer`, `stiffness?: number` | `boolean` | Triggers a NaturalMotion / Euphoria stiffness preset (`1..=30000` ms, `stiffness` default `0.45`). *(Offline-only live today: recording stub.)* |
| `host.apply_actor_impulse(actor_handle, ix, iy, iz, bone_name?)` | `actor_handle: integer`, `ix, iy, iz: number`, `bone_name?: string` | `boolean` | Applies a safety-clamped (`<= 120 N*s`) linear impulse to an actor or specific bone (`VS4`). *(Offline-only live today.)* |
| `host.set_wanted_level(level)` | `level: integer` (`0..=6`) | `boolean` | Requests escalating or clearing the active RAGE police wanted level (`0..=6`; RDR2 and GTA V clamp effective stars to `5`). *(Wired-but-unverified live.)* |
| `host.emit_shocking_event(event_type_str, x, y, z, radius_m, source_actor?)` | `event_type_str: string`, `x, y, z, radius_m: number`, `source_actor?: integer` | `boolean` | Emits a composable shocking/awareness event at `[x, y, z]` (`radius_m in 0..=250`). *(Offline-only live today: recording stub.)* |
| `host.instruct_ped_reaction(actor_handle, reaction_str, target_actor?)` | `actor_handle: integer`, `reaction_str: string`, `target_actor?: integer` | `boolean` | Instructs an NPC to enter a named reaction (`"flee"`, `"investigate"`, `"dialogue"`, `"calm"`). *(Offline-only live today: live no-op.)* |
| `host.get_world_reputation()` | — | `integer` | Returns the world / Honor reputation score (`-320..=320`). *(Offline-only live today: always `0` because live capture does not read Honor yet.)* |
| `host.adjust_world_reputation(delta)` | `delta: integer` (`-1000..=1000`, non-zero) | `boolean` | Adjusts the world / Honor reputation score. *(Offline-only live today: live no-op.)* |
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
| `host.get_wanted_level()` | *(none)* | `integer` (`0..=6`) | Returns the player's current police wanted level (`0..=5` in RDR2/GTA V). *(Offline-only live today: live capture reads `0`.)* |
| `host.query_actor(actor_handle)` | `actor_handle: integer` | `ActorQueryResult \| nil` | Returns `{ actor_handle, health_norm, stamina_norm, in_scene, flags, region_hash, pos = { x, y, z } }`. `flags` bitmask: `1=IS_PLAYER`, `2=IN_COMBAT`, `4=RAGDOLL`, `8=IN_VEHICLE`, `16=DEAD`, `32=DOWNED`, `64=MASKED`, `128=LETHAL_PENDING`. |
| `host.find_nearby_actors(x, y, z, radius_m)` | `x, y, z, radius_m: number` | `NearbyActorResult[]` | Returns up to **64** actors within `radius_m`, sorted closest-first. Each row has `{ actor_handle, dist_m, health_norm, stamina_norm, in_scene, flags, pos }`. |
| `host.get_custom_meter(actor_handle, key)` | `actor_handle: integer`, `key: string` | `number \| nil` | Reads any `backlot-cast` custom meter (`offline-only` for cross-save persistence today). |
| `host.set_custom_meter(actor_handle, key, value, decay?, min?, max?)` | `actor_handle: integer`, `key: string`, `value: number`, `decay?: number`, `min?: number`, `max?: number` | `boolean` | Creates or updates a custom meter (`decay` defaults to `0.0`, `min = 0.0`, `max = 1.0`). Great for composure, stamina, warmth, intoxication, mana, or trust gauges. |
| `host.get_core_meter(actor_handle, meter)` | `actor_handle: integer`, `meter: "health" \| "stamina" \| "comfort" \| "stress" \| "engagement" \| 0..4` | `number \| nil` | Reads a normalized core meter (`0.0..=1.0`) for `actor_handle`, or `nil` if absent. |
| `host.get_vehicles()` | *(none)* | `VehicleQueryResult[]` | Lists vehicles in the current snapshot: `{ handle, model_hash, class_hash, seat_count, occupant_count, x, y, z, engine_running, locked }`. |
| `host.get_game_clock()` | *(none)* | `number` | Continuous in-game clock in seconds. *(Offline-only live today: never written by live capture yet.)* |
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
| `host.get_police_bolo(actor_opt?)` | `actor_opt?: integer` | `PoliceBoloResult` | Returns `{ active, described_wearables, recognition_confidence, match_score }` for `actor_opt` (defaults to the player). *(Offline-only live today: never populated by live capture.)* |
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

## 6C. Complete Hook Callback Reference (All `27` Hooks)

A hook is a global function with the hook's name; define it and the sandbox calls it with `ev` (see **Tick Epoch Guard** above). Every `HookKind` (`0..=26`) is listed below with its runtime status today from `crates/backlot-runtime/src/lib.rs` and [`ROADMAP.md` — Known Gaps](/contributing/roadmap/#known-gaps). **No hook is `live-verified` yet.**

| Id | Callback | When it fires / `ev` payload | In the game today |
| :---: | :--- | :--- | :--- |
| `0` | `on_scene_start(ev)` | Scene enters active playback (`ev.scene_handle`, `ev.actor_handle`). | `wired-but-unverified` |
| `1` | `on_scene_end(ev)` | Scene finishes or aborts (`ev.scene_handle`, `ev.actor_handle`). | `wired-but-unverified` |
| `2` | `on_input_override(ev)` | Reserved input-override hook. No runtime dispatch site. | **Never fires today** |
| `3` | `on_tick_1hz(ev)` | Fixed `1 Hz` periodic tick (`50,000` instr budget; `ev.delta_sec`). | `wired-but-unverified` |
| `4` | `on_l2_prompt(ev)` | Focus/lock-on target changed (`ev.actor_handle` = new target or `0`). | `wired-but-unverified` |
| `5` | `on_prompt_selected(ev)` | Player confirms a prompt (`ev.param_hash` = prompt ID hash). | `wired-but-unverified` |
| `6` | `on_radial_selected(ev)` | Player picks a radial slice (`ev.param_hash` = action hash). | `wired-but-unverified` |
| `7` | `on_menu_action(ev)` | User clicks action or edits toggle/slider in `BacklotMenu` (`ev.param_hash` = item ID hash). | `wired-but-unverified` |
| `8` | `on_custom_event(ev)` | Dispatched when any plugin calls `host.emit_event` (`ev.param_hash` = topic, `ev.payload_hash` = payload). | `wired-but-unverified` |
| `9` | `on_witness_alert(ev)` | Bystander (`ev.scene_handle`) spots `ev.actor_handle` within `30 m` (`ev.param_hash` = tag hash, 10s cooldown). | `offline-only` (live capture omits witnesses) |
| `10` | `on_pre_death(ev)` | Actor hits lethal-interception floor (`LETHAL_PENDING` flag). | `offline-only` (flag set by `MockBridge` only) |
| `11` | `on_consequence_resolve(ev)` | Winning consequence selected (`ev.param_hash` = consequence hash). | `offline-only` (requires `on_pre_death`) |
| `12` | `on_handoff(ev)` | Winning consequence requests a `handoff_scene` (`ev.param_hash` = scene hash). | `offline-only` (requires `on_pre_death`) |
| `13` | `on_game_timer(ev)` | Scheduled `host.set_game_timer` fires (`ev.param_hash` = key hash). | `offline-only` (`game_clock_sec` not captured live) |
| `14` | `on_hotkey(ev)` | Registered `HotkeyRegistry` binding pressed (`ev.param_hash` = action ID hash). | `wired-but-unverified` |
| `15` | `on_tick_sim(ev)` | Fixed `20 Hz` tick (`10,000` instr budget; `ev.delta_sec`, `ev.delta_ms`). | `wired-but-unverified` |
| `16` | `on_frame(ev)` | Per-frame tick (`3,000` instr budget; requires `capabilities = ["on_frame"]` in `plugin.toml`). | `wired-but-unverified` |
| `17` | `on_garment_state_changed(ev)` | Garment slot state transitions (`ev.param_hash` = slot/state encoding). | `wired-but-unverified` (scene garment ops only) |
| `18` | `on_approach_failed(ev)` | Stage 1 far-actor approach times out or is blocked (`ev.scene_handle`). | `wired-but-unverified` |
| `19` | `on_actor_damaged(ev)` | **Mutable** pre-damage event interception (see `MutableHookEventView` below). | `offline-only` (no live damage source yet) |
| `20` | `on_melee_impact(ev)` | **Mutable** pre-melee-contact event interception. | `offline-only` (no live melee source yet) |
| `21` | `on_weapon_fired(ev)` | **Mutable** pre-weapon-fire event interception. | `offline-only` (no live weapon source yet) |
| `22` | `on_entity_created(ev)` | Actor first seen in snapshot (`ev.actor_handle`, `ev.param_hash` = model hash). | `wired-but-unverified` |
| `23` | `on_entity_removed(ev)` | Actor leaves snapshot (`ev.actor_handle`). | `wired-but-unverified` |
| `24` | `on_shocking_event(ev)` | **Mutable** AI/shocking event interception (`ev.event_type_hash`, `ev.radius_m`). | Fires only for plugin-injected events today |
| `25` | `on_physical_impact(ev)` | Reserved since C-ABI v0.10 for physical bump impacts. No runtime dispatch site. | **Never fires today** |
| `26` | `on_world_event(ev)` | Reserved since C-ABI v0.10 for world/witness/law events. No runtime dispatch site. | **Never fires today** |

### Mutable Event Interception Fields & Verdicts

The four mutable hooks (`on_actor_damaged`, `on_melee_impact`, `on_weapon_fired`, `on_shocking_event`) receive a `MutableHookEventView` userdata `ev`:

* **Read-only fields:** `ev.tick`, `ev.kind`, `ev.actor_handle` (alias for `target_actor` or `source_actor`), `ev.scene_handle` (`0`), `ev.param_hash` (alias for `event_type_hash`), `ev.payload_hash` (alias for `payload_u64`).
* **Mutable fields:** `ev.event_type_hash`, `ev.flags`, `ev.source_actor`, `ev.target_actor`, `ev.payload_u64`, `ev.radius_m` (`>= 0`), `ev.amount`, `ev.pos = { x = ..., y = ..., z = ... }`.
* **Return verdicts:** Return `"allow"` (or `"pass_through"`), `"cancel"` (or `"drop"` / `"handled"` to veto), `"modify"` (commit direct mutations on `ev.*`), or return a partial override table (e.g., `{ verdict = "modify", amount = ev.amount * 0.5, radius_m = 4.0 }`). See **Recipe 12** in the [Lua 5.4 Modder Cookbook](/plugins/lua-cookbook/).

---

## Next: Complete Genre Cookbook

Ready to copy-paste working patterns? See the **[Lua 5.4 Modder Cookbook](/plugins/lua-cookbook/)** for `14` CI-tested Lua 5.4 recipes covering dynamic scene triggers, defeat handoffs, custom meters, wearables/BOLO, VIP companions, 20 Hz ticks, corridor grappling, body/wardrobe overrides, native hold prompts, mutable damage interception, sync RPC, and direct clips + 3D audio.
