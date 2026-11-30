# Backlot Lua 5.4 API Reference & Modder Cookbook

> **SDK Version:** `v0.9` (133 `host.*` APIs · 35 hooks) · **Runtime:** Hardened Lua 5.4 (`mlua`) · **IDE Autocomplete:** [`types/backlot.lua`](../types/backlot.lua)
>
> Looking for C-ABI v0.8 / C++17 / Rust / C# bindings or sandbox security details? See [`plugin-sdk-guide.md`](plugin-sdk-guide.md).  
> Looking for zero-code body/wardrobe override packs & `.bsdf` baking? See [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md).

---

## Quick Setup for IDE Autocomplete (VS Code / Cursor / Neovim)

Install the **Lua Language Server (LuaLS)** extension and drop [`types/backlot.lua`](../types/backlot.lua) into your plugin workspace (or point `Lua.workspace.library` at Backlot's `types/` folder). Every `host.*` function, return table field, and `on_*` callback immediately gets inline docs, autocomplete, and type checks.

---

## Sandbox & Staging Rules at a Glance

* **Available stdlibs:** `table`, `string` *(excluding pattern functions `find`/`match`/`gmatch`/`gsub`)*, `utf8`, `math`.
* **Disabled globals:** `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`, `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, `warn`, plus `__gc` / `__close` metamethods. Use `host.import("rel/file.lua")` for multi-file plugins.
* **Budgets & Caps:** `4 MiB` Lua heap limit · per-tier instruction budgets (**`50,000`** for `on_tick_1hz` & event hooks, **`10,000`** for 20 Hz `on_tick_sim`, **`3,000`** for opt-in `on_frame` requiring `capabilities = ["on_frame"]` in `plugin.toml`) · `64` staged actions per callback (`MAX_STAGED_ACTIONS`) · `1,024` bytes max key length (`MAX_INTERN_KEY_LEN`) · `4,096` bytes max cosave value.
* **Transactional Rollback:** All mutating/UI calls (`queue_trigger_scene`, `set_custom_meter`, `register_*`, `acquire_lease`, etc.) are **staged** and only committed if the chunk or hook returns cleanly without error or budget exhaustion.
* **Hook Return Values:** Return `"handled"` to stop lower-priority plugins from receiving the event, or `"pass_through"` (or `nil`) to continue propagation.
* **Tick Epoch Guard:** Every hook receives `ev` (`ev.tick`, `ev.scene_handle`, `ev.actor_handle`, `ev.param_hash`, `ev.delta_sec`, `ev.delta_ms`). Never cache `ev` across ticks—reading a stale `ev` raises an error.

---

## 1. Core, Config, Imports, Events & Cosave

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.intern(s)` | `s: string` (`<= 1024 B`) | `integer` (`i64`) | Losslessly computes Backlot's 64-bit FNV-1a hash (`InternedId`). Cache hashes at top-level load time to compare against `ev.param_hash`. |
| `host.get_config(key)` | `key: string` | `string \| nil` | Reads merged plugin settings from `plugin.toml` `[config]` overridden by `%LOCALAPPDATA%\Backlot\user\overrides.toml`. |
| `host.verify_view_epoch(view_tick)` | `view_tick: integer` | `boolean` | Explicitly asserts `view_tick` matches the currently executing hook tick; throws a runtime error on stale ticks. |
| `host.import(rel_path)` | `rel_path: string` | `any` | Loads and evaluates a sibling Lua file inside your plugin directory (`<= 2 MiB`, text-only, path-traversal blocked, circular imports rejected). |
| `host.get_save_data(key)` | `key: string` | `string \| nil` | Reads a string from this plugin's isolated namespace in the current save slot's `GTASIM1` sidecar file. |
| `host.set_save_data(key, value)` | `key: string`, `value: string` (`<= 4096 B`) | `boolean` | Persists a string in this plugin's `GTASIM1` cosave namespace (up to 256 keys per plugin). Returns `false` on empty key or oversized value. |
| `host.emit_event(topic, actor?, payload?)` | `topic: string`, `actor?: integer`, `payload?: string \| integer` | `boolean` | Publishes an async inter-plugin event dispatched to all plugins defining `on_custom_event(ev)`. String payloads are interned into a 64-bit hash. |

---

## 2. UI, Pause Menu & Hotkeys

> **Tip:** For static settings tabs and default hotkeys, you can also declare a zero-code `menu.toml` alongside `plugin.toml` (`schemas/menu.schema.json`). Use the Lua calls below when you want dynamic runtime menus or HUD updates.

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.register_prompt(id, scene_id, label, input_hint?, priority)` | `id, scene_id, label: string`, `input_hint?: string`, `priority: integer` | `boolean` | Registers/updates a contextual L2 focus prompt. Set `scene_id = ""` to handle selection manually in `on_prompt_selected(ev)`. |
| `host.register_radial(id, category, action, label, priority)` | `id, category, action, label: string`, `priority: integer` | `boolean` | Adds/updates a Backlot radial wheel slice. Selection triggers `on_radial_selected(ev)` with `ev.param_hash == host.intern(action)`. |
| `host.set_hud_meter(id, meter_key, label, value_norm, visible)` | `id, meter_key, label: string`, `value_norm: number`, `visible: boolean` | `boolean` | Displays or updates a normalized HUD bar (`0.0..=1.0`). Great for stamina, composure, suspicion, mana, or temperature widgets. |
| `host.register_menu_tab(tab_id, title, priority)` | `tab_id, title: string`, `priority: integer` | `boolean` | Creates a plugin-owned tab in `BacklotMenu`. |
| `host.register_menu_toggle(tab_id, item_id, label, default_bool, priority)` | `tab_id, item_id, label: string`, `default_bool: boolean`, `priority: integer` | `boolean` | Registers a persistent boolean toggle inside `tab_id` (user edits save to `menu_settings.json` and trigger `on_menu_action`). |
| `host.register_menu_slider(tab_id, item_id, label, default, min, max, step, priority)` | `tab_id, item_id, label: string`, `default, min, max, step: number`, `priority: integer` | `boolean` | Registers a persistent numeric slider inside `tab_id`. |
| `host.register_menu_action(tab_id, item_id, label, priority)` | `tab_id, item_id, label: string`, `priority: integer` | `boolean` | Registers a clickable button inside `tab_id` (triggers `on_menu_action(ev)` with `ev.param_hash == host.intern(item_id)`). |
| `host.register_hotkey(action_id, label, vk_code, modifiers?, allow_conflict?)` | `action_id, label: string`, `vk_code: integer`, `modifiers?: string[]`, `allow_conflict?: boolean` | `boolean` | Registers a conflict-arbitrated Windows Virtual-Key binding (`modifiers` entries: `"shift"`, `"ctrl"`, `"alt"`). Fires `on_hotkey(ev)` with `ev.param_hash == host.intern(action_id)`. |

---

## 3. Scene Control & Catalog Queries

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.query_scenes(filter?)` | `filter?: { tags?, exclude_tags?, min_roles?, max_roles?, anchor? }` | `SceneCatalogEntry[]` | Dynamically discovers scenes across all installed packs (so your plugin works with *any* community animation pack without hardcoding pack IDs!). Each entry has `{ id, hash, pack_id, display_name, role_count, tags, allowed_anchors }`. |
| `host.queue_trigger_scene(scene_id, actors, anchor?)` | `scene_id: string`, `actors: integer \| integer[]` (1..8), `anchor?: string` | `boolean` | Starts a single- or multi-actor choreographed scene by ID (e.g., `"acme.pack:wall_pin"`). Automatically runs Stage 1 approach, IK, and clean teardown. |
| `host.queue_abort_scene(scene_handle)` | `scene_handle: integer` | `boolean` | Cleanly aborts an active scene, restoring outfits, collisions, AI locks, and cameras. |
| `host.set_scene_intensity(scene_handle, intensity)` | `scene_handle: integer`, `intensity: number` | `boolean` | Smoothly scales active scene intensity (drives additive facial expressions and pacing curves). |
| `host.submit_scene_input(scene_handle, role, action)` | `scene_handle: integer`, `role: string`, `action: string` | `boolean` | Submits a branch/window action (e.g., `"melee_counter"`, `"escalate"`, `"break_free"`) matching an active scene edge or `branch_input` window. |
| `host.jump_to_node(scene_handle, node_id, opts?)` | `scene_handle: integer`, `node_id: string`, `opts?: { match_mode?: "none" \| "best_pose" \| "match_phase" }` | `boolean` | Transitions an active scene directly to a specific node ID with crossfade blending and optional entry pose/phase matching. |
| `host.set_scene_phase_warp(scene_handle, profile)` | `scene_handle: integer`, `profile: "linear" \| "snap_apex" \| "heavy_impact" \| "beat_synced" \| 0..3` | `boolean` | Sets the phase-warp cadence profile for an active scene. |
| `host.get_contact_telemetry(scene_handle, socket_id)` | `scene_handle: integer`, `socket_id: string` | `{ depth_m, normalized_depth, radial_offset_x, radial_offset_z, radial_strain, axial_velocity_mps, entry_contact } \| nil` | Returns frame-level corridor contact telemetry for a scene socket, or `nil` if unavailable. |
| `host.set_spring_bone_scale(scene_handle, scale)` | `scene_handle: integer`, `scale: number` (`>= 0.0`) | `boolean` | Scales spring-bone secondary motion amplitude for an active scene. |
| `host.set_garment_state(actor, slot, state)` | `actor: integer`, `slot: string \| 0..10`, `state: string \| 0..3` | `boolean` | Stages a deferred garment slot state transition (`"worn"`, `"open"`, `"displaced"`, `"removed"`) and triggers `on_garment_state_changed`. |
| `host.get_garment_state(actor, slot)` | `actor: integer`, `slot: string \| 0..10` | `string \| nil` | Returns the last tracked garment state string (`"worn"`, `"open"`, `"displaced"`, `"removed"`) or `nil`. |

---

## 4. World, Actors, Vehicles & Meters

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.get_player()` | *(none)* | `integer \| nil` | Returns the player's opaque 64-bit `EntityHandle`. |
| `host.get_lock_on_target()` | *(none)* | `integer \| nil` | Returns the NPC the player is currently focusing/targeting (L2 lock-on). |
| `host.get_wanted_level()` | *(none)* | `integer` (`0..=5`) | Returns the player's current police wanted level. |
| `host.query_actor(actor_handle)` | `actor_handle: integer` | `ActorQueryResult \| nil` | Returns `{ actor_handle, health_norm, stamina_norm, in_scene, flags, region_hash, model_hash, pos = { x, y, z } }`. `flags` bitmask: `1=IS_PLAYER`, `2=IN_COMBAT`, `4=RAGDOLL`, `8=IN_VEHICLE`, `16=DEAD`, `32=DOWNED`, `64=MASKED`, `128=LETHAL_PENDING`. |
| `host.find_nearby_actors(x, y, z, radius_m)` | `x, y, z, radius_m: number` | `NearbyActorResult[]` | Returns up to **64** actors within `radius_m`, sorted closest-first. Each row has `{ actor_handle, dist_m, health_norm, stamina_norm, in_scene, flags, model_hash, pos }`. |
| `host.get_custom_meter(actor_handle, key)` | `actor_handle: integer`, `key: string` | `number \| nil` | Reads any `backlot-cast` custom meter (persisted across saves for Promoted/VIP actors). |
| `host.set_custom_meter(actor_handle, key, value, decay?, min?, max?)` | `actor_handle: integer`, `key: string`, `value: number`, `decay?: number`, `min?: number`, `max?: number` | `boolean` | Creates or updates a custom meter (`decay` defaults to `0.0`, `min = 0.0`, `max = 1.0`). Great for composure, stamina, warmth, intoxication, mana, or trust gauges. |
| `host.get_vehicles()` | *(none)* | `VehicleQueryResult[]` | Lists vehicles in the current snapshot: `{ handle, model_hash, class_hash, seat_count, occupant_count, x, y, z, engine_running, locked }`. |
| `host.get_game_clock()` | *(none)* | `number` | Continuous in-game clock in seconds (survives save/load and advances across sleep/time-skips). |
| `host.get_delta_sec()` | *(none)* | `number` | Returns the current tick's elapsed simulation delta in seconds (framerate-independent timing helper; also available as `ev.delta_sec` / `ev.delta_ms`). |
| `host.get_time_of_day()` | *(none)* | `{ time_of_day_sec, hour, minute, second }` | Returns the live in-game wall-clock time of day (`0..=86399` sec). |
| `host.get_player_cash()` | *(none)* | `integer` | Returns the player's live cash balance in cents (e.g., `2600` = `\$26.00`). |
| `host.adjust_player_cash(delta_cents)` | `delta_cents: integer` | `boolean` | Adds (`> 0`) or subtracts (`< 0`) player cash in cents via the active game's native economy bridge. |
| `host.get_world_reputation()` | *(none)* | `integer` | Reads the player's game-native world reputation / honor stat value. |
| `host.adjust_world_reputation(delta)` | `delta: integer` | `boolean` | Adjusts the player's game-native world reputation / honor stat by `delta`. |
| `host.show_subtitle(text, duration_ms?)` | `text: string`, `duration_ms?: integer` | `boolean` | Displays a native in-game bottom-center subtitle / objective toast (`duration_ms` defaults to `4000`). |
| `host.set_actor_follow(actor, target, speed?, stop_dist_m?)` | `actor, target: integer`, `speed?: number`, `stop_dist_m?: number` | `boolean` | Tasks `actor` to follow `target` on foot (default `speed = 1.0`, `stop_dist_m = 2.0`). |
| `host.task_go_to_coord(actor, x, y, z, speed?)` | `actor: integer`, `x, y, z: number`, `speed?: number` | `boolean` | Tasks `actor` to walk/navigate to `(x, y, z)` (default `speed = 1.0`). |
| `host.clear_actor_tasks(actor)` | `actor: integer` | `boolean` | Clears active movement/animation tasks on `actor`. |
| `host.play_anim(actor, anim_dict, anim_clip, duration_ms?, flags?)` | `actor: integer`, `anim_dict, anim_clip: string`, `duration_ms?: integer`, `flags?: integer` | `boolean` | Streams `anim_dict` and plays `anim_clip` on `actor` via the active game's native task bridge. |
| `host.play_paired_anim(actor_a, actor_b, anim_dict, clip_a, clip_b, opts?)` | `actor_a, actor_b: integer`, `anim_dict, clip_a, clip_b: string`, `opts?: { playlist?, slot_a?, slot_b? }` | `boolean` | Aligns two actors at a shared origin and plays paired animations (with optional adapter slot/playlist hints). |
| `host.restore_outfit(actor)` | `actor: integer` | `boolean` | Restores `actor`'s default outfit preset after garment state transitions. |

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
| `host.acquire_lease(actor, scope, priority?, ttl_sec?, emergency_mask?)` | `actor: integer`, `scope: string \| 0..5`, `priority?: integer`, `ttl_sec?: number`, `emergency_mask?: integer` | `boolean` | Claims exclusive control of a channel in `EntityLeaseRegistry` (`"observe_only"`, `"gaze_and_speech"`, `"upper_body_gesture"`, `"full_body_scene"`, `"vehicle_seat"`, `"appearance"`). Default `emergency_mask = 0b111` auto-releases on combat/ragdoll/death. |
| `host.release_leases()` | *(none)* | `boolean` | Releases all active leases owned by this plugin. |
| `host.propose_consequence(target, category, consequence, priority, weight, handoff_scene?)` | `target: integer`, `category, consequence: string`, `priority: integer`, `weight: number`, `handoff_scene?: string` | `boolean` | Submits a candidate outcome to `ConsequenceRegistry` (e.g., inside `on_pre_death`). Highest priority tier wins, then weighted random selection picks the winner and dispatches `on_consequence_resolve` / `on_handoff`. |
| `host.set_lethal_interception(actor, enabled, floor_norm?)` | `actor: integer`, `enabled: boolean`, `floor_norm?: number` | `boolean` | Arms pre-death defeat interception (`floor_norm` defaults to `0.05`). When `actor` reaches the floor, `on_pre_death(ev)` fires instead of instant death. |
| `host.set_pacified(actor_a, actor_b, pacified, clear_combat?)` | `actor_a, actor_b: integer`, `pacified: boolean`, `clear_combat?: boolean` | `boolean` | Mutually stops two actors from attacking each other (`clear_combat` defaults to `true`), preventing infinite AI re-aggro loops after defeat, surrender, or defusal. |
| `host.promote_actor_vip(actor, alias?)` | `actor: integer`, `alias?: string` | `boolean` | Promotes an NPC to `ActorTier::Vip`, exempting their meters, tags, timers, and relationships from LRU eviction in save sidecars. |
| `host.set_game_timer(actor, key, delay_game_sec, repeat_sec?)` | `actor: integer`, `key: string`, `delay_game_sec: number`, `repeat_sec?: number` | `boolean` | Schedules a persistent in-game clock timer that survives save/load and fires `on_game_timer(ev)` (`ev.param_hash == host.intern(key)`) even across multi-hour sleep/time-skips. |

---

## 6b. Sprint A Primitives: StateBag, ChannelArbiter, GameplayTags, Pull Queries & Ergonomics

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.state_get(target_kind, target_id?, key)` | `target_kind: "world"\|"plugin"\|"actor"\|"vehicle"\|"scene"`, `target_id?: integer`, `key: string` | `bool\|int\|number\|string\|nil` | Reads from the unified `StateBagRegistry`. |
| `host.state_set(target_kind, target_id?, key, value, opts?)` | `target_kind`, `target_id?`, `key: string`, `value`, `opts?: { persist?, shared?, ttl_sec? }` | `boolean` | Writes typed values to `StateBagRegistry` with optional `GTASIM1` persistence, visibility, and TTL. |
| `host.acquire_channel(actor, channel, key, value, ttl_sec?)` | `actor: integer` (`0` = world), `channel: string\|0..11`, `key: string`, `value`, `ttl_sec?: number` | `boolean` | Claims a composable channel (`control_lock`, `hud_hidden`, `fast_travel`, `time_scale`, `combat_ignored`, `ambient_suspend`, `ai_flags`, `agency_flags`, `forbid_scene`, `transform_pin`, `gravity_scale`, `invincible`). |
| `host.release_channel(actor, channel, key)` | `actor: integer`, `channel: string\|0..11`, `key: string` | `boolean` | Releases a keyed channel claim. |
| `host.query_channel(actor, channel)` | `actor: integer`, `channel: string\|0..11` | `{ mask, scalar, flag, owner_count }\|nil` | Reads composed bitmask/scalar/flag state for an arbitrated channel. |
| `host.has_tag(actor, prefix)` | `actor: integer`, `prefix: string` | `boolean` | Hierarchical dotted `GameplayTag` prefix check (`"Status.Defeated"` matches `"Status.Defeated.Bound"`). |
| `host.add_tag(actor, tag, duration_sec?)` | `actor: integer`, `tag: string`, `duration_sec?: number` | `boolean` | Adds a dotted `GameplayTag` with optional TTL. |
| `host.remove_tag(actor, tag)` | `actor: integer`, `tag: string` | `boolean` | Removes a dotted `GameplayTag`. |
| `host.is_body_zone_exposed(actor, zone_tag)` | `actor: integer`, `zone_tag: string` | `boolean` | Single-truth body-zone exposure query derived from `GarmentState` (e.g. `"BodyZone.Torso"`). |
| `host.get_actor_identity(actor)` | `actor: integer` | `table\|nil` | Pulls cold identity metadata (`display_name`, `model_hash`, `body_type`, `species`, `rig_profile`, `posture`, `is_companion`, `is_law_enforcement`, `heading_yaw_rad`). |
| `host.get_player_companions()` | *(none)* | `integer[]` | Returns active companion actor handles. |
| `host.list_tracked_actors()` | *(none)* | `integer[]` | Returns all actor handles currently tracked by `ActorSim`. |
| `host.get_relationship(actor_a, actor_b)` | `actor_a, actor_b: integer` | `table\|nil` | Pulls pairwise `{ affinity, trust, tension, interaction_count, last_interaction_tick }`. |
| `host.adjust_relationship(actor_a, actor_b, affinity, trust?, tension?)` | `actor_a, actor_b: integer`, deltas | `boolean` | Adjusts pairwise relationship memory. |
| `host.get_district_rumors(district)` | `district: string\|integer` | `table[]` | Pulls active rumors from `WorldChronicle`. |
| `host.record_rumor(district, actor, kind, intensity?)` | `district: string\|integer`, `actor: integer`, `kind: string`, `intensity?: number` | `boolean` | Records a new district rumor in `WorldChronicle`. |
| `host.set_stat_modifier(actor, stat_key, mod_key, op, value, ttl_sec?)` | `actor: integer`, `stat_key, mod_key: string`, `op: "add"\|"mul"\|"override"`, `value: number`, `ttl_sec?: number` | `boolean` | Adds a keyed composable stat modifier on an actor. |
| `host.clear_stat_modifier(actor, stat_key, mod_key)` | `actor: integer`, `stat_key, mod_key: string` | `boolean` | Clears a keyed stat modifier. |
| `host.get_effective_stat(actor, stat_key, base?)` | `actor: integer`, `stat_key: string`, `base?: number` | `number` | Evaluates the effective stat after applying all active modifiers to `base` (default `1.0`). |
| `host.advance_game_clock(delta_sec)` | `delta_sec: number` | `boolean` | Advances the in-game clock and fires `on_time_skip` for jumps `>= 60` s. |
| `host.resolve_consequences(target_actor, category?)` | `target_actor: integer`, `category?: string\|integer` | `boolean` | Resolves queued `ConsequenceRegistry` proposals immediately. |
| `host.is_plugin_loaded(plugin_id)` | `plugin_id: string` | `boolean` | Soft-dependency check for another loaded plugin. |
| `host.is_pack_loaded(pack_id)` | `pack_id: string` | `boolean` | Soft-dependency check for a loaded animation/content pack. |
| `host.try_call(fn, ...)` | `fn: function`, `...` | `boolean, any` | Catches ordinary Lua/RPC errors while ALWAYS re-raising budget/memory limit errors. |
| `host.on(hook_name, filter_or_fn, fn?)` | `hook_name: string`, optional `{ topic?, scene_hash?, actor? }`, `fn` | `boolean` | Registers a filtered hook callback without manual dispatch boilerplate. |
| `host.export(name, fn)` | `name: string`, `fn: function` | `boolean` | Exports a named function for synchronous inter-mod RPC. |
| `host.call_export(plugin_id, name, ...)` | `plugin_id, name: string`, `...` | `any` | Calls an exported function on another plugin (re-entrancy guarded). |
| `host.read_mod_file(rel_path)` | `rel_path: string` | `string\|nil` | Reads a UTF-8 file (`<= 256 KiB`) inside `<plugin_dir>/data/`. |
| `host.write_mod_file(rel_path, content)` | `rel_path, content: string` | `boolean` | Writes a UTF-8 file (`<= 256 KiB`) inside `<plugin_dir>/data/`. |
| `host.export_preset(name, tbl)` | `name: string`, `tbl: table` | `boolean` | Exports a JSON preset to `<plugin_dir>/presets/<name>.json`. |
| `host.import_preset(name)` | `name: string` | `table\|nil` | Imports a JSON preset from `<plugin_dir>/presets/<name>.json`. |
| `host.get_locale()` | *(none)* | `string` | Returns the active user locale code (e.g. `"en-US"`). |
| `host.log(level, message)` | `level: "debug"\|"info"\|"warn"\|"error"`, `message: string` | `boolean` | Writes a structured message to the Backlot plugin log buffer. |

*Also available in Sprint A:* O(N) non-ReDoS `string.split`, `string.trim`, `string.replace`, `string.starts_with`, `string.ends_with`, and budget-enforced cooperative tasks via `backlot.spawn(function(ctx) ctx:wait_sec(1.0); ctx:wait_event("topic") end)`.

---

## 6c. Sprint B Primitives: Scene Director, Multi-Slot Furniture, Decals/Facial, Economy/Law & Controller UI

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.navigate_to_node(scene_handle, target_node_id)` | `scene_handle: integer`, `target_node_id: string` | `boolean` | Computes the shortest BFS path across scene edges (including cross-pack reverse edges) and enqueues transitions to `target_node_id`. |
| `host.stall_scene_transition(scene_handle, stall_sec)` | `scene_handle: integer`, `stall_sec: number` | `boolean` | Holds automatic node completion / `auto_transitions` for `stall_sec` seconds. |
| `host.replace_scene_actor(scene_handle, role_slot, new_actor)` | `scene_handle: integer`, `role_slot: string`, `new_actor: integer` | `boolean` | Swaps `new_actor` into a live scene slot, cleanly restoring the outgoing actor's AI and appearance. |
| `host.transition_to_scene(scene_handle, next_scene_id)` | `scene_handle: integer`, `next_scene_id: string` | `boolean` | Smoothly transitions an active scene's cast and anchor into `next_scene_id`. |
| `host.relocate_scene(scene_handle, anchor_opt?, x?, y?, z?, yaw?)` | `scene_handle: integer`, optional anchor/origin | `boolean` | Moves an active scene to a new anchor and/or world position + yaw. |
| `host.spectator_takeover(scene_handle, role_slot, actor_handle)` | `scene_handle: integer`, `role_slot: string`, `actor_handle: integer` | `boolean` | Lets a spectator (typically the player) take over a role slot in an active scene. |
| `host.play_sequence(scene_handle, seq_id)` | `scene_handle: integer`, `seq_id: string` | `boolean` | Enqueues a declarative `[[sequences]]` node list onto an active scene. |
| `host.query_anchor_models(tag_prefix?)` | `tag_prefix?: string` | `table[]` | Queries multi-slot `[[anchor_models]]` definitions optionally filtered by dotted tag prefix (e.g. `"Furniture.Bench"`). |
| `host.get_garment_info(actor_handle, slot)` | `actor_handle: integer`, `slot: string\|integer` | `table\|nil` | Returns rich garment metadata and strip policy (`always_remove`, `never_remove`, `strip_layer`, available variants). |
| `host.apply_decal(actor_handle, decal_id, zone_tag, opacity?, ttl_sec?, wash_in_water?)` | `actor_handle: integer`, `decal_id, zone_tag: string`, optional floats/bool | `boolean` | Applies or stacks a body-zone decal with TTL decay and optional automatic swim-cleaning. |
| `host.clear_decals(actor_handle, zone_opt?)` | `actor_handle: integer`, `zone_opt?: string` | `boolean` | Clears decals on an actor (all zones or a specific `zone_tag`). |
| `host.get_decals(actor_handle)` | `actor_handle: integer` | `table[]` | Lists active stacked decals `{ decal_id, zone_tag, opacity, stacks, wash_in_water }`. |
| `host.set_surface_scalars(actor_handle, opts)` | `actor_handle: integer`, `{ wetness?, sweat?, dirt? }` | `boolean` | Sets RAGE-aligned wetness, sweat, and dirt scalars (`0.0..=1.0`). |
| `host.get_surface_scalars(actor_handle)` | `actor_handle: integer` | `{ wetness, sweat, dirt }` | Reads current surface scalars for an actor. |
| `host.set_facial_layer(actor_handle, layer, expression, mask?, weight?, ttl_sec?)` | `actor_handle: integer`, `layer: "base"\|"dialogue"\|"scene"\|"reactive"\|0..3`, `expression: string` | `boolean` | Drives the 4-layer channel-masked `FacialMixer` with automatic mouth arbitration. |
| `host.clear_facial_layer(actor_handle, layer)` | `actor_handle: integer`, `layer` | `boolean` | Clears a facial mixer layer on an actor. |
| `host.transfer_actor_cash(from_actor, to_actor, amount_cents)` | `from_actor, to_actor: integer`, `amount_cents: integer` | `boolean` | Transfers minor currency units between two actors. |
| `host.transfer_actor_weapon(from_actor, to_actor, weapon)` | `from_actor, to_actor: integer`, `weapon: string\|integer` | `boolean` | Transfers a weapon between two actors. |
| `host.stash_put(container_id, item_id, category, qty?, metadata?)` | `container_id, item_id, category: string`, `qty?: integer`, `metadata?: string` | `boolean` | Stores items in a named `StashRegistry` container. |
| `host.stash_take(container_id, item_id, qty?)` | `container_id, item_id: string`, `qty?: integer` | `boolean` | Removes items from a named `StashRegistry` container. |
| `host.stash_list(container_id)` | `container_id: string` | `table[]` | Lists all stored `{ item_id, category, quantity, metadata }` entries in a stash. |
| `host.emit_sound_stimulus(x, y, z, radius_m, tag, source_opt?)` | coords, `radius_m: number`, `tag: string`, `source_opt?: integer` | `boolean` | Broadcasts a world sound stimulus to nearby AI/witnesses. |
| `host.report_crime(suspect, crime_tag, severity?, witness_opt?)` | `suspect: integer`, `crime_tag: string`, `severity?: number`, `witness_opt?: integer` | `boolean` | Reports a crime against `suspect` into the native law/witness pipeline. |
| `host.trigger_arrest(suspect, officer_opt?, reason_opt?)` | `suspect: integer`, `officer_opt?: integer`, `reason_opt?: string` | `boolean` | Triggers an arrest handoff on `suspect`. |
| `host.register_zone(zone_id, x, y, z, radius_m, tag_opt?)` | `zone_id: string`, coords, `radius_m: number`, `tag_opt?: string` | `boolean` | Registers a spherical trigger zone that emits `"zone.enter"` / `"zone.exit"` custom events. |
| `host.unregister_zone(zone_id)` | `zone_id: string` | `boolean` | Unregisters a spatial trigger zone. |
| `host.show_choice_modal(req_id, title, prompt, options, opts?)` | `req_id`, `title, prompt: string`, `options: table`, `opts?: { cancellable?, timeout_sec? }` | `boolean` | Displays a cancellable controller-first choice modal (resolved via `on_choice_resolved`). |
| `host.cancel_choice_modal()` | *(none)* | `boolean` | Cancels the active choice modal. |
| `host.start_qte(qte_id, label, duration_sec, spec)` | `qte_id`, `label: string`, `duration_sec: number`, `spec: table` | `boolean` | Starts a non-blocking QTE (`kind`: `"press"`, `"mash"`, or `"timing_bar"`, resolved via `on_qte_finished`). |
| `host.cancel_qte()` | *(none)* | `boolean` | Cancels the active QTE. |
| `host.update_menu_item(item_id, opts)` | `item_id: string`, `{ label?, toggle?, slider?, text?, selected? }` | `boolean` | Dynamically updates a registered menu item (e.g., from `on_menu_open`). |
| `host.ask_text(req_id, title, default_opt?)` | `req_id`, `title: string`, `default_opt?: string` | `boolean` | Queues an interactive text-entry prompt request. |

---

## 6d. Sprint C Primitives: Corridor v2 Contacts, World Bone Reads, 3D Debug Draw & Conditional Prompt Visibility

| Function | Parameters | Returns | Used For & Notes |
| :--- | :--- | :--- | :--- |
| `host.get_active_contacts(scene_handle)` | `scene_handle: integer` | `table[]` | Returns all active corridor contact telemetry records `{ socket_id, entry_contact, depth_m, normalized_depth, radial_offset_x, radial_offset_z, radial_strain, axial_velocity_mps }` on a scene. |
| `host.get_world_bone_transform(actor_handle, bone)` | `actor_handle: integer`, `bone: string\|integer` | `table\|nil` | Reads the live world-space bone transform `{ x, y, z, qx, qy, qz, qw, sx, sy, sz }` for a canonical or custom bone. |
| `host.draw_debug_line(x1, y1, z1, x2, y2, z2, rgba?, ttl_sec?)` | start/end coords, `rgba?: integer`, `ttl_sec?: number` | `boolean` | Queues a 3D wireframe debug line segment for live alignment & physics inspection. |
| `host.draw_debug_sphere(x, y, z, radius_m, rgba?, ttl_sec?)` | center coords, `radius_m: number`, `rgba?: integer`, `ttl_sec?: number` | `boolean` | Queues a 3D wireframe debug sphere gizmo. |
| `host.set_prompt_visible(prompt_id, visible)` | `prompt_id: string`, `visible: boolean` | `boolean` | Dynamically shows or hides an owned interaction prompt (e.g., from `on_l2_prompt` based on focused NPC `model_hash`, distance, or time of day). |

---

## 7. Genre Cookbook: "Which Primitive Should I Use?"

Every recipe below uses **only APIs shipped in SDK v0.7 today** and passes `backlot-cli conformance`.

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
*Inspect live `[[anim_layers]]` traces (`host.trace_anim_layers`), wearables (`host.get_wearables`), and garment states (`host.get_garment_state`) alongside zero-code override packs (see [`body-wardrobe-override-guide.md`](body-wardrobe-override-guide.md)).*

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

---

## 8. Verify Every Lua Plugin Before Launching the Game

Run the Backlot conformance suite locally (or let your AI coding agent run it with `--format json`):

```bash
cargo run -p backlot-cli -- conformance path/to/your-plugin/plugin.lua --format json
```
