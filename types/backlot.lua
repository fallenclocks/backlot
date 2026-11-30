---@meta
--- Backlot Lua 5.4 Plugin SDK Type Definitions (C-ABI v0.7 / SDK v0.7)
--- Drop this file into your editor workspace (VS Code / Cursor / Neovim with LuaLS)
--- for full autocomplete, inline hover documentation, and static type checking.
---
--- Sandbox note: `io`, `os`, `package`, `debug`, `coroutine`, `require`, `dofile`,
--- `loadfile`, `load`, `collectgarbage`, `pcall`, `xpcall`, `warn`, and Lua pattern
--- functions (`string.find`, `string.match`, `string.gmatch`, `string.gsub`) are disabled.
--- Use `host.import("rel/path.lua")` for local module loading inside your plugin folder.

--- 64-bit canonical FNV-1a hash returned by `host.intern(str)`.
---@alias InternedHash integer

--- Opaque 64-bit generational handle for a RAGE entity (`(gen << 32) | raw`). Never treat as a pointer.
---@alias EntityHandle integer

--- Opaque 64-bit active scene instance handle.
---@alias SceneHandle integer

--- Return value for any Backlot hook callback.
--- `"handled"` stops propagation to lower-priority plugins; `"pass_through"` (or `nil`) continues.
---@alias HookResult '"handled"' | '"pass_through"'

--- Canonical wearable slot name accepted by `host.set_wearable`.
---@alias WearableName '"hat"' | '"glasses"' | '"mask"' | '"jacket"' | '"gloves"' | '"bag"' | '"exposed_torso"' | '"exposed_lower"' | '"uniform"'

--- Entity lease scope accepted by `host.acquire_lease` (canonical name or numeric discriminant `0..=4`).
---@alias LeaseScope '"observe_only"' | '"observe"' | '"gaze_and_speech"' | '"gaze"' | '"speech"' | '"upper_body_gesture"' | '"upper_body"' | '"full_body_scene"' | '"full_body"' | '"vehicle_seat"' | '"vehicle"' | '"appearance"' | 0 | 1 | 2 | 3 | 4 | 5
---@alias GarmentSlot '"hat"' | '"eyewear"' | '"mask"' | '"outerwear"' | '"top"' | '"under_top"' | '"bottom"' | '"under_bottom"' | '"footwear"' | '"gloves"' | '"accessory"' | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10
---@alias GarmentState '"worn"' | '"open"' | '"displaced"' | '"removed"' | 0 | 1 | 2 | 3

--- Hotkey modifier name accepted by `host.register_hotkey`.
---@alias KeyModifier '"shift"' | '"ctrl"' | '"alt"'

--- Epoch-enforced event payload passed to every `on_*` hook callback.
--- Reading any field after the active tick ends raises a Lua runtime error.
---@class HookEventView
---@field tick integer Current simulation tick ID.
---@field scene_handle SceneHandle Active scene handle (`0` if not scene-scoped).
---@field actor_handle EntityHandle Relevant actor handle (`0` if global/world-scoped).
---@field param_hash InternedHash Context-specific 64-bit hash (e.g., input action, prompt/radial/menu/hotkey ID, topic, timer key; microsecond delta for `on_tick_sim`/`on_frame`).
---@field delta_sec number Elapsed seconds for this tick (`0.05` nominal on 20 Hz `on_tick_sim`, frame delta on `on_frame`).
---@field delta_ms number Elapsed milliseconds for this tick (`delta_sec * 1000.0`).

---@class Vec3Table
---@field x number
---@field y number
---@field z number

---@class ActorQueryResult
---@field actor_handle EntityHandle
---@field health_norm number Normalized health in `0.0..=1.0`.
---@field stamina_norm number Normalized stamina in `0.0..=1.0`.
---@field in_scene boolean `true` if participating in an active Backlot scene.
---@field flags integer Bitmask of `ActorStateFlags` (`1=IS_PLAYER, 2=IN_COMBAT, 4=RAGDOLL, 8=IN_VEHICLE, 16=DEAD, 32=DOWNED, 64=MASKED, 128=LETHAL_PENDING`).
---@field region_hash InternedHash Canonical district/venue hash.
---@field model_hash integer Engine archetype / ped model hash (e.g. RAGE JOAAT hash, `0` if unavailable).
---@field pos Vec3Table World position in meters (`z_up_rh`).

---@class NearbyActorResult
---@field actor_handle EntityHandle
---@field dist_m number Euclidean distance in meters from the query point.
---@field health_norm number Normalized health in `0.0..=1.0`.
---@field stamina_norm number Normalized stamina in `0.0..=1.0`.
---@field in_scene boolean
---@field flags integer Bitmask of `ActorStateFlags`.
---@field model_hash integer Engine archetype / ped model hash (`0` if unavailable).
---@field pos Vec3Table

---@class SceneQueryFilter
---@field tags? string[] Scene must contain ALL listed tags.
---@field exclude_tags? string[] Scene must contain NONE of the listed tags.
---@field min_roles? integer Minimum required/defined role count.
---@field max_roles? integer Maximum role count.
---@field anchor? string Required entry in `allowed_anchors` (e.g., `"open_ground"`, `"wall"`, `"vehicle"`).

---@class SceneCatalogEntry
---@field id string Fully qualified `<pack.id>:<scene.id>`.
---@field hash InternedHash Canonical 64-bit hash of `id`.
---@field pack_id string Owning pack identifier.
---@field display_name string Human-readable scene title.
---@field role_count integer Number of actor roles declared in the scene.
---@field tags string[] Scene classification tags.
---@field allowed_anchors string[] Supported anchor types.

---@class EntityTagEntry
---@field tag string Canonical tag string (from `[[distributions]]` or `host.add_status_tag`).
---@field pack_id string Provenance pack ID (or plugin/runtime origin).
---@field rule_id string Provenance rule ID.

---@class WearablesResult
---@field bits integer Raw `WearableFlags` bitmask.
---@field hat boolean
---@field glasses boolean
---@field mask boolean
---@field jacket boolean
---@field gloves boolean
---@field bag boolean
---@field exposed_torso boolean
---@field exposed_lower boolean
---@field uniform boolean
---@field outfit_hash InternedHash Hash of current outfit/variation combination.
---@field bolo_match number Police BOLO recognition confidence for this actor (`0.0` if inactive, else `0.10..=1.0`).

---@class PoliceBoloResult
---@field active boolean Whether an active police BOLO description exists.
---@field described_wearables integer Bitmask of `WearableFlags` on the police description.
---@field recognition_confidence number Base BOLO recognition confidence (`0.0..=1.0`).
---@field match_score number Effective match score for the queried actor (or player if omitted).

---@class AnimLayerTraceEntry
---@field pack_id string Pack that declared this `[[anim_layers]]` rule.
---@field layer_id string Layer rule identifier.
---@field slot string Target layer slot (e.g., `"idle"`, `"locomotion"`, `"upper_body"`).
---@field priority integer Rule evaluation priority.
---@field matched boolean Whether the condition tree evaluated to `true`.
---@field selected boolean Whether this rule won its slot on the current tick.
---@field reason string Diagnostic explanation of why the layer matched, won, or was skipped/yielded.

---@class VehicleQueryResult
---@field handle EntityHandle
---@field model_hash InternedHash Vehicle model hash.
---@field class_hash InternedHash Vehicle class hash.
---@field seat_count integer Total seats in the vehicle.
---@field occupant_count integer Current occupant count.
---@field x number World X coordinate.
---@field y number World Y coordinate.
---@field z number World Z coordinate.
---@field engine_running boolean
---@field locked boolean

--- Global Backlot host API table injected into every Lua 5.4 plugin sandbox.
---@class BacklotHost
host = {}

-- ============================================================================
-- Core, Config, Module Import, Events & Cosave
-- ============================================================================

--- Computes the canonical 64-bit FNV-1a hash (`InternedId`) for `s`, bitcast losslessly to Lua `i64`.
--- Raises an error if `#s > 1024`.
---@param s string
---@return InternedHash
function host.intern(s) end

--- Reads a merged configuration value from `plugin.toml` `[config]` + `%LOCALAPPDATA%\Backlot\user\overrides.toml`.
---@param key string Config key (<= 1024 bytes).
---@return string | nil
function host.get_config(key) end

--- Explicitly asserts that `view_tick` matches the currently executing hook's tick epoch.
--- Raises a Lua runtime error if called with a stale tick.
---@param view_tick integer
---@return boolean
function host.verify_view_epoch(view_tick) end

--- Loads and evaluates a UTF-8 Lua module relative to this plugin's directory (<= 2 MiB, no path traversal, cycle-checked).
---@param rel_path string Relative path inside the plugin directory (e.g., `"helpers.lua"`).
---@return any
function host.import(rel_path) end

--- Reads a plugin-namespaced string value from the active save slot's `GTASIM1` sidecar cosave.
---@param key string Save key (<= 1024 bytes).
---@return string | nil
function host.get_save_data(key) end

--- Stages a write to this plugin's namespaced `GTASIM1` cosave (`value` <= 4096 bytes; max 256 keys per plugin).
--- Returns `false` if `key` is empty or `value` exceeds 4096 bytes.
---@param key string
---@param value string
---@return boolean
function host.set_save_data(key, value) end

--- Publishes an asynchronous inter-plugin event dispatched to all plugins implementing `on_custom_event(ev)`.
---@param topic_str string Non-empty topic name (hashed into `ev.param_hash` or routed by topic).
---@param actor_opt? EntityHandle Optional actor handle (`0` if omitted).
---@param payload_opt? string | integer Optional payload string (interned) or 64-bit integer.
---@return boolean
function host.emit_event(topic_str, actor_opt, payload_opt) end

-- ============================================================================
-- UI, Pause Menu & Hotkeys (Staged per chunk/hook; rolled back on error)
-- ============================================================================

--- Registers or updates an interaction prompt shown on L2 focus / contextual targeting.
---@param id_str string Unique prompt identifier within this plugin.
---@param scene_id_str string Target scene ID (or `""` if handled in `on_prompt_selected`).
---@param label string Display text shown to the player.
---@param input_hint? string Optional button/control hint (e.g., `"INPUT_CONTEXT"`).
---@param priority integer Sort priority (higher appears first).
---@return boolean
function host.register_prompt(id_str, scene_id_str, label, input_hint, priority) end

--- Registers or updates an entry on the Backlot radial wheel (handled in `on_radial_selected`).
---@param id_str string Unique entry ID.
---@param category_str string Radial category name.
---@param action_str string Action key hashed into `ev.param_hash` on selection.
---@param label string Display label.
---@param priority integer Sort priority.
---@return boolean
function host.register_radial(id_str, category_str, action_str, label, priority) end

--- Registers or updates a normalized HUD meter (`value_norm` clamped to `0.0..=1.0`).
---@param id_str string Unique HUD widget ID.
---@param meter_key_str string Canonical meter key (or `""` for purely manual `value_norm`).
---@param label string Display label.
---@param value_norm number Normalized fill value in `0.0..=1.0`.
---@param visible boolean Whether the meter is currently shown.
---@return boolean
function host.set_hud_meter(id_str, meter_key_str, label, value_norm, visible) end

--- Registers a plugin-owned tab in the Backlot Pause Menu (`BacklotMenu`).
---@param tab_id_str string Unique tab identifier.
---@param title string Tab title shown in the menu header.
---@param priority integer Tab sort priority.
---@return boolean
function host.register_menu_tab(tab_id_str, title, priority) end

--- Registers a boolean toggle item inside `tab_id_str` (dispatches `on_menu_action` on change).
---@param tab_id_str string Non-empty parent tab ID.
---@param item_id_str string Unique item ID (hashed into `ev.param_hash`).
---@param label string Display label.
---@param default_bool boolean Initial value (overridden by persisted `menu_settings.json` if saved).
---@param priority integer Sort priority within the tab.
---@return boolean
function host.register_menu_toggle(tab_id_str, item_id_str, label, default_bool, priority) end

--- Registers a numeric slider inside `tab_id_str` (dispatches `on_menu_action` on change).
---@param tab_id_str string Non-empty parent tab ID.
---@param item_id_str string Unique item ID.
---@param label string Display label.
---@param default_val number Initial value.
---@param min_val number Minimum value.
---@param max_val number Maximum value.
---@param step_val number Increment step size.
---@param priority integer Sort priority within the tab.
---@return boolean
function host.register_menu_slider(tab_id_str, item_id_str, label, default_val, min_val, max_val, step_val, priority) end

--- Registers a clickable action button inside `tab_id_str` (dispatches `on_menu_action` on click).
---@param tab_id_str string Non-empty parent tab ID.
---@param item_id_str string Unique item ID.
---@param label string Button label.
---@param priority integer Sort priority within the tab.
---@return boolean
function host.register_menu_action(tab_id_str, item_id_str, label, priority) end

--- Registers a conflict-aware hotkey binding in `HotkeyRegistry` (dispatches `on_hotkey` with `ev.param_hash == host.intern(action_id)`).
---@param action_id string Non-empty canonical action identifier.
---@param label string Human-readable description shown in the keybind menu.
---@param vk_code integer Windows Virtual-Key code (e.g., `0x74` for F5, `0x4B` for K).
---@param modifiers_opt? KeyModifier[] Optional list of modifiers (e.g., `{"ctrl", "shift"}`).
---@param allow_conflict_opt? boolean If `true`, shares the binding instead of yielding on collision (default `false`).
---@return boolean
function host.register_hotkey(action_id, label, vk_code, modifiers_opt, allow_conflict_opt) end

-- ============================================================================
-- Scene Control & Catalog Queries
-- ============================================================================

--- Stages an abort request for an active scene instance (triggers clean teardown & outfit/AI restore).
---@param scene_handle SceneHandle
---@return boolean
function host.queue_abort_scene(scene_handle) end

--- Stages a deferred multi-actor scene trigger by scene ID (e.g., `"acme.pack:wall_pin"`).
---@param scene_id_str string Non-empty scene ID.
---@param actor_handle_or_tbl EntityHandle | EntityHandle[] Single actor handle or ordered role array (1..=8 actors).
---@param anchor_str_opt? string Optional anchor type override (e.g., `"wall"`, `"open_ground"`).
---@return boolean
function host.queue_trigger_scene(scene_id_str, actor_handle_or_tbl, anchor_str_opt) end

--- Searches loaded pack manifests for scenes matching the optional filter table.
---@param filter? SceneQueryFilter
---@return SceneCatalogEntry[]
function host.query_scenes(filter) end

--- Smoothly adjusts an active scene's intensity scalar (drives additive facial expression & pacing curves).
---@param scene_handle SceneHandle
---@param intensity number Finite intensity scalar (typically `0.0..=1.0`).
---@return boolean
function host.set_scene_intensity(scene_handle, intensity) end

--- Submits a named branch/window input action for `role` inside an active scene.
---@param scene_handle SceneHandle
---@param role string Role slot name (e.g., `"initiator"`, `"target"`).
---@param action string Action name matching a scene edge/window `input_action`.
---@return boolean
function host.submit_scene_input(scene_handle, role, action) end

--- Transitions an active scene directly to `node_id` (using the scene's configured crossfade).
---@param scene_handle SceneHandle
---@param node_id string Target node ID defined in the scene's `[[scenes.nodes]]`.
---@param opts? { match_mode?: "none" | "best_pose" | "match_phase" } Optional entry pose/phase matching mode.
---@return boolean
function host.jump_to_node(scene_handle, node_id, opts) end

--- Sets the phase-warp cadence profile for an active scene.
---@param scene_handle SceneHandle
---@param profile "linear" | "snap_apex" | "heavy_impact" | "beat_synced" | integer Profile name or integer `0..=3`.
---@return boolean
function host.set_scene_phase_warp(scene_handle, profile) end

--- Returns frame-level corridor contact telemetry for `(scene_handle, socket_id)`, or `nil` if unavailable.
---@param scene_handle SceneHandle
---@param socket_id string Corridor socket identifier.
---@return { depth_m: number, normalized_depth: number, radial_offset_x: number, radial_offset_z: number, radial_strain: number, axial_velocity_mps: number, entry_contact: boolean } | nil
function host.get_contact_telemetry(scene_handle, socket_id) end

--- Scales spring-bone secondary motion amplitude for an active scene (`>= 0.0`).
---@param scene_handle SceneHandle
---@param scale number Non-negative finite scale factor (`1.0` = default).
---@return boolean
function host.set_spring_bone_scale(scene_handle, scale) end

--- Stages a deferred garment slot state transition for `actor_handle`.
---@param actor_handle EntityHandle
---@param slot GarmentSlot Garment slot name or numeric ID (`0..=10`).
---@param state GarmentState Target garment state (`"worn"`, `"open"`, `"displaced"`, `"removed"`, or `0..=3`).
---@return boolean
function host.set_garment_state(actor_handle, slot, state) end

--- Returns the last tracked garment state string (`"worn"`, `"open"`, `"displaced"`, `"removed"`) for `actor_handle` and `slot`, or `nil`.
---@param actor_handle EntityHandle
---@param slot GarmentSlot Garment slot name or numeric ID (`0..=10`).
---@return '"worn"' | '"open"' | '"displaced"' | '"removed"' | nil
function host.get_garment_state(actor_handle, slot) end

-- ============================================================================
-- World, Actors, Vehicles & Meters
-- ============================================================================

--- Returns a read-only snapshot for `actor_handle`, or `nil` if unknown / `0`.
---@param actor_handle EntityHandle
---@return ActorQueryResult | nil
function host.query_actor(actor_handle) end

--- Reads a custom `backlot-cast` meter for `actor_handle`, or `nil` if unset.
---@param actor_handle EntityHandle
---@param key_str string Canonical meter key (e.g., `"needs:composure"`).
---@return number | nil
function host.get_custom_meter(actor_handle, key_str) end

--- Stages creating or updating a custom `backlot-cast` meter on `actor_handle`.
---@param actor_handle EntityHandle
---@param key string Canonical meter key.
---@param value number New value (clamped to `min..=max`).
---@param decay_opt? number Per-second decay rate applied by `ActorSim` (default `0.0`).
---@param min_opt? number Minimum clamp bound (default `0.0`).
---@param max_opt? number Maximum clamp bound (default `1.0`).
---@return boolean
function host.set_custom_meter(actor_handle, key, value, decay_opt, min_opt, max_opt) end

--- Returns the current player `EntityHandle`, or `nil` if unavailable.
---@return EntityHandle | nil
function host.get_player() end

--- Returns the player's current L2 / focus lock-on target `EntityHandle`, or `nil`.
---@return EntityHandle | nil
function host.get_lock_on_target() end

--- Returns the player's current wanted level (`0..=5`).
---@return integer
function host.get_wanted_level() end

--- Returns up to 64 actors within `radius_m` meters of `(x, y, z)`, sorted closest-first.
---@param x number
---@param y number
---@param z number
---@param radius_m number Non-negative finite search radius in meters.
---@return NearbyActorResult[]
function host.find_nearby_actors(x, y, z, radius_m) end

--- Returns snapshots of all vehicles in the current `WorldSnapshot`.
---@return VehicleQueryResult[]
function host.get_vehicles() end

--- Returns the continuous in-game world clock in seconds (advances across time skips and persists across saves).
---@return number
function host.get_game_clock() end

--- Returns the current tick's elapsed simulation delta in seconds (framerate-independent timing helper).
---@return number
function host.get_delta_sec() end

--- Returns the current in-game time of day (`0..=86399` seconds plus `hour`, `minute`, `second`).
---@return { time_of_day_sec: integer, hour: integer, minute: integer, second: integer }
function host.get_time_of_day() end

--- Returns the player's current cash balance in minor currency units (cents).
---@return integer
function host.get_player_cash() end

--- Stages adjusting the player's cash balance by `delta_cents` (positive adds, negative subtracts).
---@param delta_cents integer
---@return boolean
function host.adjust_player_cash(delta_cents) end

--- Returns the player's current game-native world reputation / honor stat value.
---@return integer
function host.get_world_reputation() end

--- Stages adjusting the player's game-native world reputation / honor stat by `delta`.
---@param delta integer
---@return boolean
function host.adjust_world_reputation(delta) end

--- Displays a native in-game subtitle / objective toast for `duration_ms` milliseconds (default `4000`).
---@param text string
---@param duration_ms? integer
---@return boolean
function host.show_subtitle(text, duration_ms) end

--- Tasks `actor_handle` to follow `target_handle` at `speed` (default `1.0`) stopping within `stop_dist_m` meters (default `2.0`).
---@param actor_handle EntityHandle
---@param target_handle EntityHandle
---@param speed? number
---@param stop_dist_m? number
---@return boolean
function host.set_actor_follow(actor_handle, target_handle, speed, stop_dist_m) end

--- Tasks `actor_handle` to walk/navigate to world coordinates `(x, y, z)` at `speed` (default `1.0`).
---@param actor_handle EntityHandle
---@param x number
---@param y number
---@param z number
---@param speed? number
---@return boolean
function host.task_go_to_coord(actor_handle, x, y, z, speed) end

--- Clears active movement/animation tasks on `actor_handle`.
---@param actor_handle EntityHandle
---@return boolean
function host.clear_actor_tasks(actor_handle) end

--- Requests `anim_dict` and plays `anim_clip` on `actor_handle` (`duration_ms = -1` for clip length, `flags = 1` default).
---@param actor_handle EntityHandle
---@param anim_dict string
---@param anim_clip string
---@param duration_ms? integer
---@param flags? integer
---@return boolean
function host.play_anim(actor_handle, anim_dict, anim_clip, duration_ms, flags) end

--- Aligns `actor_a` and `actor_b` at a shared origin and plays paired clips from `anim_dict`.
--- Optional `opts` table (`{ playlist?, slot_a?, slot_b? }`) lets engine adapters bind native anim-scene slots when available.
---@param actor_a EntityHandle
---@param actor_b EntityHandle
---@param anim_dict string
---@param clip_a string
---@param clip_b string
---@param opts? { playlist?: string, slot_a?: string, slot_b?: string }
---@return boolean
function host.play_paired_anim(actor_a, actor_b, anim_dict, clip_a, clip_b, opts) end

--- Restores `actor_handle`'s default outfit preset after garment changes.
---@param actor_handle EntityHandle
---@return boolean
function host.restore_outfit(actor_handle) end

-- ============================================================================
-- Status Tags, Entity Distributions, Wearables, Police BOLO & Layer Traces
-- ============================================================================

--- Stages adding a status tag to `actor_handle` (`duration_opt = nil` makes the tag permanent until removed).
---@param actor_handle EntityHandle
---@param tag string Canonical tag name.
---@param duration_opt? number Optional positive duration in simulation seconds.
---@return boolean
function host.add_status_tag(actor_handle, tag, duration_opt) end

--- Stages removing a status tag from `actor_handle`.
---@param actor_handle EntityHandle
---@param tag string
---@return boolean
function host.remove_status_tag(actor_handle, tag) end

--- Returns all active entity tags (with `pack_id` / `rule_id` provenance) for `actor_handle`.
---@param actor_handle EntityHandle
---@return EntityTagEntry[]
function host.get_entity_tags(actor_handle) end

--- Fast membership test checking whether `actor_handle` currently has `tag_str`.
---@param actor_handle EntityHandle
---@param tag_str string
---@return boolean
function host.has_entity_tag(actor_handle, tag_str) end

--- Returns RAGE 9 wearable slot flags, `outfit_hash`, and police BOLO match score for `actor_handle`, or `nil`.
---@param actor_handle EntityHandle
---@return WearablesResult | nil
function host.get_wearables(actor_handle) end

--- Stages equipping or removing a tracked wearable/prop slot on `actor_handle` (runtime-only, not persisted).
---@param actor_handle EntityHandle
---@param wearable_name WearableName
---@param equipped boolean `true` to equip, `false` to remove.
---@param prop_hash_opt? InternedHash Optional prop/variation hash (`0` for default).
---@return boolean
function host.set_wearable(actor_handle, wearable_name, equipped, prop_hash_opt) end

--- Returns the current police BOLO description and effective recognition match score for `actor_opt` (defaults to player).
---@param actor_opt? EntityHandle
---@return PoliceBoloResult
function host.get_police_bolo(actor_opt) end

--- Returns structured evaluation diagnostics explaining which `[[anim_layers]]` matched or were skipped for `actor_handle`.
---@param actor_handle EntityHandle
---@return AnimLayerTraceEntry[]
function host.trace_anim_layers(actor_handle) end

-- ============================================================================
-- Living-World Guardrails (Leases, Consequences, Pacify, VIPs & Timers)
-- ============================================================================

--- Stages acquiring a scoped entity lease in `EntityLeaseRegistry` to prevent mod-vs-mod AI/animation fighting.
---@param actor_handle EntityHandle
---@param scope_val LeaseScope Lease scope (`"observe_only"`, `"gaze_and_speech"`, `"upper_body_gesture"`, `"full_body_scene"`, `"vehicle_seat"`, `"appearance"`, or `0..=5`).
---@param priority_opt? integer Preemption priority (default `0`).
---@param ttl_opt? number Optional lease TTL in seconds (auto-expires if not renewed).
---@param mask_opt? integer `EmergencyReleaseMask` bitmask (default `0b111` = release on combat, ragdoll, or death/downed).
---@return boolean
function host.acquire_lease(actor_handle, scope_val, priority_opt, ttl_opt, mask_opt) end

--- Stages releasing all active entity leases owned by this plugin.
---@return boolean
function host.release_leases() end

--- Proposes a prioritized, weighted outcome in `ConsequenceRegistry` (e.g., from `on_pre_death` or `on_consequence_resolve`).
---@param target_actor EntityHandle
---@param category string Consequence category (e.g., `"defeat"`, `"arrest"`, `"surrender"`).
---@param consequence string Canonical consequence ID.
---@param priority integer Higher-priority tier wins before weighted selection.
---@param weight number Positive finite selection weight within the winning priority tier.
---@param handoff_scene_opt? string Optional scene ID to trigger if this consequence wins.
---@return boolean
function host.propose_consequence(target_actor, category, consequence, priority, weight, handoff_scene_opt) end

--- Enables or disables pre-death lethal damage interception on `actor_handle` (triggers `on_pre_death` instead of instant death).
---@param actor_handle EntityHandle
---@param enabled boolean
---@param floor_opt? number Normalized health floor in `0.0..=1.0` (default `0.05`).
---@return boolean
function host.set_lethal_interception(actor_handle, enabled, floor_opt) end

--- Mutually pacifies or un-pacifies two actors (prevents AI re-aggro loops after defeat/surrender/defuse).
---@param actor_a EntityHandle
---@param actor_b EntityHandle
---@param pacified boolean
---@param clear_combat_opt? boolean Whether to clear active combat tasks (default `true`).
---@return boolean
function host.set_pacified(actor_a, actor_b, pacified, clear_combat_opt) end

--- Promotes `actor_handle` to `ActorTier::Vip`, exempting their `ActorProfile` from LRU eviction in save sidecars.
---@param actor_handle EntityHandle
---@param alias_opt? string Optional human-readable alias stored on the actor's signature.
---@return boolean
function host.promote_actor_vip(actor_handle, alias_opt) end

--- Schedules a persistent in-game clock timer on `actor_handle` that survives save/load and fires `on_game_timer(ev)` across time skips.
---@param actor_handle EntityHandle
---@param key string Canonical timer key (hashed into `ev.param_hash` when fired).
---@param delay_game_sec number Non-negative delay in in-game seconds.
---@param repeat_opt? number Optional positive repeat interval in in-game seconds.
---@return boolean
function host.set_game_timer(actor_handle, key, delay_game_sec, repeat_opt) end

-- ============================================================================
-- Stage 10C Sprint A: StateBag, ChannelArbiter, GameplayTags, Pull Queries & Ergonomics
-- ============================================================================

---@alias StateTargetKind "world" | "plugin" | "actor" | "vehicle" | "scene"
---@alias ChannelName "control_lock" | "hud_hidden" | "fast_travel" | "time_scale" | "combat_ignored" | "ambient_suspend" | "ai_flags" | "agency_flags" | "forbid_scene" | "transform_pin" | "gravity_scale" | "invincible"
---@alias StatModOp "add" | "mul" | "override" | 0 | 1 | 2

--- Reads a value from the unified `StateBagRegistry` for `(target_kind, target_id, key)`.
---@param target_kind StateTargetKind
---@param target_id? integer Target handle or plugin hash (`0` for `"world"`).
---@param key string
---@return boolean | integer | number | string | nil
function host.state_get(target_kind, target_id, key) end

--- Writes a typed value to the unified `StateBagRegistry` (`opts = { persist?, shared?, ttl_sec? }`).
---@param target_kind StateTargetKind
---@param target_id? integer
---@param key string
---@param value boolean | integer | number | string | nil
---@param opts? { persist?: boolean, shared?: boolean, ttl_sec?: number }
---@return boolean
function host.state_set(target_kind, target_id, key, value, opts) end

--- Acquires a keyed claim on an arbitrated channel (`control_lock`, `agency_flags`, `time_scale`, etc.).
---@param actor_handle EntityHandle Use `0` for world-scoped channels.
---@param channel ChannelName | integer
---@param key string Unique claim key within this plugin.
---@param value boolean | integer | number | { mask?: integer, scalar?: number, flag?: boolean, ttl_sec?: number, emergency_mask?: integer }
---@param ttl_sec? number
---@return boolean
function host.acquire_channel(actor_handle, channel, key, value, ttl_sec) end

--- Releases a keyed claim on an arbitrated channel.
---@param actor_handle EntityHandle
---@param channel ChannelName | integer
---@param key string
---@return boolean
function host.release_channel(actor_handle, channel, key) end

--- Queries the composed value and claim count for an arbitrated channel.
---@param actor_handle EntityHandle
---@param channel ChannelName | integer
---@return { mask: integer, scalar: number, flag: boolean, owner_count: integer } | nil
function host.query_channel(actor_handle, channel) end

--- Hierarchical dotted `GameplayTag` prefix check (e.g. `"Status.Defeated"` matches `"Status.Defeated.Bound"`).
---@param actor_handle EntityHandle
---@param prefix string
---@return boolean
function host.has_tag(actor_handle, prefix) end

--- Adds a canonical dotted `GameplayTag` to `actor_handle` with optional TTL in seconds.
---@param actor_handle EntityHandle
---@param tag string
---@param duration_sec? number
---@return boolean
function host.add_tag(actor_handle, tag, duration_sec) end

--- Removes a canonical dotted `GameplayTag` from `actor_handle`.
---@param actor_handle EntityHandle
---@param tag string
---@return boolean
function host.remove_tag(actor_handle, tag) end

--- Returns `true` if `zone_tag` (e.g. `"BodyZone.Torso"`, `"BodyZone.Lower"`) is exposed per single-truth `GarmentState`.
---@param actor_handle EntityHandle
---@param zone_tag string
---@return boolean
function host.is_body_zone_exposed(actor_handle, zone_tag) end

--- Pulls cold actor identity metadata (`display_name`, `model_hash`, `body_type`, `species`, `posture`, `is_companion`, `is_law_enforcement`).
---@param actor_handle EntityHandle
---@return { display_name: string, model_hash: integer, body_type: string, species: string, rig_profile: string, posture: string, is_companion: boolean, is_law_enforcement: boolean, heading_yaw_rad: number } | nil
function host.get_actor_identity(actor_handle) end

--- Returns active companion actor handles following or allied with the player.
---@return EntityHandle[]
function host.get_player_companions() end

--- Returns all actor handles currently tracked by `ActorSim`.
---@return EntityHandle[]
function host.list_tracked_actors() end

--- Pulls pairwise relationship memory (`affinity`, `trust`, `tension`) between two actors.
---@param actor_a EntityHandle
---@param actor_b EntityHandle
---@return { affinity: number, trust: number, tension: number, interaction_count: integer, last_interaction_tick: integer } | nil
function host.get_relationship(actor_a, actor_b) end

--- Stages an incremental adjustment to pairwise relationship memory between two actors.
---@param actor_a EntityHandle
---@param actor_b EntityHandle
---@param affinity_delta number
---@param trust_delta? number
---@param tension_delta? number
---@return boolean
function host.adjust_relationship(actor_a, actor_b, affinity_delta, trust_delta, tension_delta) end

--- Pulls active rumors recorded in `WorldChronicle` for `district` (name or hash).
---@param district string | integer
---@return { kind: string, actor_handle: EntityHandle, intensity: number, tick: integer }[]
function host.get_district_rumors(district) end

--- Records a rumor in `WorldChronicle` for `district` (name or hash).
---@param district string | integer
---@param actor_handle EntityHandle
---@param kind string
---@param intensity? number
---@return boolean
function host.record_rumor(district, actor_handle, kind, intensity) end

--- Attaches a keyed composable stat modifier (`"add"`, `"mul"`, or `"override"`) on `actor_handle`.
---@param actor_handle EntityHandle
---@param stat_key string
---@param mod_key string
---@param op StatModOp
---@param value number
---@param ttl_sec? number
---@return boolean
function host.set_stat_modifier(actor_handle, stat_key, mod_key, op, value, ttl_sec) end

--- Removes a keyed stat modifier from `actor_handle`.
---@param actor_handle EntityHandle
---@param stat_key string
---@param mod_key string
---@return boolean
function host.clear_stat_modifier(actor_handle, stat_key, mod_key) end

--- Computes the effective stat value on `actor_handle` after applying all active modifiers to `base_value` (default `1.0`).
---@param actor_handle EntityHandle
---@param stat_key string
---@param base_value? number
---@return number
function host.get_effective_stat(actor_handle, stat_key, base_value) end

--- Advances the in-game clock by `delta_sec` seconds (firing `on_time_skip` for jumps `>= 60` s and expiring timers).
---@param delta_sec number
---@return boolean
function host.advance_game_clock(delta_sec) end

--- Triggers immediate resolution of queued proposals in `ConsequenceRegistry` for `target_actor`.
---@param target_actor EntityHandle
---@param category? string | integer
---@return boolean
function host.resolve_consequences(target_actor, category) end

--- Returns `true` if another plugin with `plugin_id` is currently loaded.
---@param plugin_id string
---@return boolean
function host.is_plugin_loaded(plugin_id) end

--- Returns `true` if an animation/content pack with `pack_id` is currently loaded.
---@param pack_id string
---@return boolean
function host.is_pack_loaded(pack_id) end

--- Safe error-catching wrapper around `fn(...)`; catches ordinary runtime/RPC errors while never swallowing budget or memory limits.
---@param fn function
---@param ... any
---@return boolean, any
function host.try_call(fn, ...) end

--- Registers a filtered hook callback (`host.on("custom_event", { topic = "..." }, fn)` or `host.on("tick_1hz", fn)`).
---@param hook_name string
---@param filter_or_fn function | { topic?: string | integer, scene_hash?: integer, actor?: EntityHandle }
---@param fn? fun(ev: HookEventView): HookResult?
---@return boolean
function host.on(hook_name, filter_or_fn, fn) end

--- Exports a named Lua function for synchronous inter-mod RPC via `host.call_export`.
---@param name string
---@param fn function
---@return boolean
function host.export(name, fn) end

--- Synchronously invokes an exported RPC function on another loaded Lua plugin (re-entrancy guarded).
---@param plugin_id string
---@param name string
---@param ... any
---@return any
function host.call_export(plugin_id, name, ...) end

--- Reads a UTF-8 file (`<= 256 KiB`) strictly confined to `<plugin_dir>/data/`.
---@param rel_path string
---@return string | nil
function host.read_mod_file(rel_path) end

--- Writes a UTF-8 file (`<= 256 KiB`) strictly confined to `<plugin_dir>/data/`.
---@param rel_path string
---@param content string
---@return boolean
function host.write_mod_file(rel_path, content) end

--- Serializes a Lua table as JSON (`<= 256 KiB`) to `<plugin_dir>/presets/<name>.json`.
---@param name string
---@param tbl table
---@return boolean
function host.export_preset(name, tbl) end

--- Loads a JSON preset table from `<plugin_dir>/presets/<name>.json`, or `nil` if absent.
---@param name string
---@return table | nil
function host.import_preset(name) end

--- Returns the active user locale code (e.g. `"en-US"`).
---@return string
function host.get_locale() end

--- Emits a structured log message (`level`: `"debug" | "info" | "warn" | "error"` or `0..3`).
---@param level "debug" | "info" | "warn" | "error" | integer
---@param message string
---@return boolean
function host.log(level, message) end

---@class BacklotTaskCtx
local BacklotTaskCtx = {}
---@param sec number
function BacklotTaskCtx:wait_sec(sec) end
---@param topic string | integer
function BacklotTaskCtx:wait_event(topic) end

---@class BacklotGlobal
backlot = {}

--- Spawns a budget-enforced cooperative task (`backlot.spawn(function(ctx) ctx:wait_sec(1.0) end)`).
---@param fn fun(ctx: BacklotTaskCtx)
---@return boolean
function backlot.spawn(fn) end

-- ============================================================================
-- Optional Global Hook Callbacks (Define any subset in your `plugin.lua`)
-- ============================================================================

--- Called when a Backlot scene begins (`ev.scene_handle`, `ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_scene_start = nil

--- Called when a Backlot scene finishes or aborts (`ev.scene_handle`, `ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_scene_end = nil

--- Called when a player input action can be intercepted (`ev.param_hash` = action hash).
---@type fun(ev: HookEventView): HookResult?
on_input_override = nil

--- Called once per simulation second (`1 Hz`) for ambient logic, meter updates, and periodic checks.
---@type fun(ev: HookEventView): HookResult?
on_tick_1hz = nil

--- Called when the player focuses an actor with L2 / interaction target (`ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_l2_prompt = nil

--- Called when the player activates a registered interaction prompt (`ev.param_hash` = prompt ID hash).
---@type fun(ev: HookEventView): HookResult?
on_prompt_selected = nil

--- Called when the player selects a registered radial wheel entry (`ev.param_hash` = action hash).
---@type fun(ev: HookEventView): HookResult?
on_radial_selected = nil

--- Called when the player toggles, slides, or clicks a Backlot Pause Menu item (`ev.param_hash` = item ID hash).
---@type fun(ev: HookEventView): HookResult?
on_menu_action = nil

--- Called when any plugin publishes an event via `host.emit_event` (`ev.param_hash` = topic/payload hash).
---@type fun(ev: HookEventView): HookResult?
on_custom_event = nil

--- Called when a bystander witnesses a flagged scene (`ev.actor_handle` = witness/subject, `ev.param_hash` = tag hash).
---@type fun(ev: HookEventView): HookResult?
on_witness_alert = nil

--- Called when an actor with lethal interception hits the health floor (`ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_pre_death = nil

--- Called when `ConsequenceRegistry` resolves competing proposals (`ev.actor_handle`, `ev.param_hash` = winning consequence hash).
---@type fun(ev: HookEventView): HookResult?
on_consequence_resolve = nil

--- Called when a consequence hands off control to a follow-up scene or plugin (`ev.actor_handle`, `ev.param_hash`).
---@type fun(ev: HookEventView): HookResult?
on_handoff = nil

--- Called when a persistent `host.set_game_timer` fires (`ev.actor_handle`, `ev.param_hash` = `host.intern(key)`).
---@type fun(ev: HookEventView): HookResult?
on_game_timer = nil

--- Called when a registered hotkey fires (`ev.param_hash` = `host.intern(action_id)`).
---@type fun(ev: HookEventView): HookResult?
on_hotkey = nil

--- Called at fixed simulation cadence (default `20 Hz` / `50ms`, hitch-clamped max 1 fire/frame, `10,000` instruction budget).
--- Use `ev.delta_sec` / `ev.delta_ms` for responsive combat, ability timing, and active companion logic.
---@type fun(ev: HookEventView): HookResult?
on_tick_sim = nil

--- Called every main frame (`60+ Hz`, strict `3,000` instruction budget).
--- Requires explicit opt-in via `capabilities = ["on_frame"]` in `plugin.toml`.
---@type fun(ev: HookEventView): HookResult?
on_frame = nil

--- Called when an actor's garment slot transitions state (`ev.actor_handle` = actor, `ev.param_hash` encodes `(slot << 8) | state`).
---@type fun(ev: HookEventView): HookResult?
on_garment_state_changed = nil

--- Called when a far-actor approach/rendezvous fails or times out (`ev.scene_handle`, `ev.actor_handle`, `ev.param_hash` = reason hash).
---@type fun(ev: HookEventView): HookResult?
on_approach_failed = nil

--- Called when a `StateBagRegistry` key changes (`ev.scene_handle` = target kind, `ev.actor_handle` = target id, `ev.param_hash` = key hash, `ev.payload` = key name).
---@type fun(ev: HookEventView): HookResult?
on_state_changed = nil

--- Called when the player transitions regions/venues (`ev.scene_handle` = prev region hash, `ev.actor_handle` = player, `ev.param_hash` = new region hash).
---@type fun(ev: HookEventView): HookResult?
on_region_changed = nil

--- Called when the in-game clock jumps forward by `>= 60` seconds (`ev.extra_f32` = delta game seconds).
---@type fun(ev: HookEventView): HookResult?
on_time_skip = nil

--- Called when an unrecognized command is entered in the in-game developer console (`ev.param_hash` = command hash, `ev.payload` = argument string).
---@type fun(ev: HookEventView): HookResult?
on_console_command = nil

--- Optional live hot-reload hook: return a JSON-serializable table to preserve across reload.
---@type fun(): table?
on_reload_save = nil

--- Optional live hot-reload hook: receives the table returned by `on_reload_save()`.
---@type fun(state: table)
on_reload_restore = nil
