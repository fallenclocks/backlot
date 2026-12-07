---@meta
--- Backlot Lua 5.4 Plugin SDK Type Definitions (C-ABI v0.12 / SDK v0.12)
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

--- Return value for mutable pre-resolution event hooks (`on_actor_damaged`, `on_melee_impact`, `on_weapon_fired`, `on_shocking_event`).
---@alias HookVerdict '"allow"' | '"modify"' | '"cancel"' | '"pass_through"' | '"handled"' | '"rewrite"' | '"drop"'

--- Canonical wearable slot name accepted by `host.set_wearable`.
---@alias WearableName '"hat"' | '"glasses"' | '"mask"' | '"jacket"' | '"gloves"' | '"bag"' | '"exposed_torso"' | '"exposed_lower"' | '"uniform"'

--- Entity lease scope accepted by `host.acquire_lease` (canonical name or numeric discriminant `0..=5`).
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
---@field payload_hash InternedHash Optional 64-bit payload hash (`0` if unset; forwarded on `on_custom_event` and bridge events).
---@field delta_sec number Elapsed seconds for this tick (`0.05` nominal on 20 Hz `on_tick_sim`, frame delta on `on_frame`).
---@field delta_ms number Elapsed milliseconds for this tick (`delta_sec * 1000.0`).

--- Mutable epoch-enforced event view passed to pre-resolution event interception hooks (`v0.9+`).
---@class MutableHookEventView
---@field tick integer Current simulation tick ID (read-only).
---@field kind integer Raw `HookKind` discriminant (read-only).
---@field event_type_hash integer Mutable 32-bit native event/damage/weapon hash.
---@field flags integer Mutable event flags bitmask.
---@field source_actor EntityHandle Mutable source/instigator actor handle (`0` if none).
---@field target_actor EntityHandle Mutable target/victim actor handle (`0` if none).
---@field actor_handle EntityHandle Read-only convenience alias for `target_actor` (or `source_actor`).
---@field scene_handle SceneHandle Always `0` for non-scene events.
---@field param_hash InternedHash Read-only alias for `event_type_hash`.
---@field payload_hash integer Alias for `payload_u64`.
---@field payload_u64 integer Mutable 64-bit event payload.
---@field radius_m number Mutable finite non-negative stimulus radius in meters.
---@field amount number Mutable finite event magnitude (e.g., damage amount).
---@field pos Vec3Table Mutable world coordinates `{ x, y, z }`.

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
---@field pos Vec3Table World position in meters (`z_up_rh`).

---@class NearbyActorResult
---@field actor_handle EntityHandle
---@field dist_m number Euclidean distance in meters from the query point.
---@field health_norm number Normalized health in `0.0..=1.0`.
---@field stamina_norm number Normalized stamina in `0.0..=1.0`.
---@field in_scene boolean
---@field flags integer Bitmask of `ActorStateFlags`.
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

--- Reads a merged configuration value from `plugin.toml` `[default_config]` + `%LOCALAPPDATA%\Backlot\user\overrides.toml`.
---@param key string Config key (<= 1024 bytes).
---@return string | nil
function host.get_config(key) end

--- Emits a non-transactional structured log entry into `logs/backlot.log`.
--- Preserved even if the enclosing hook callback subsequently throws an error or rolls back.
---@param level "debug"|"info"|"warn"|"error"|string
---@param msg string Log message (trimmed, truncated cleanly at 1,024 UTF-8 bytes).
---@return boolean
function host.log(level, msg) end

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
---@param topic_str string Non-empty topic name (hashed into `ev.param_hash`).
---@param actor_opt? EntityHandle Optional actor handle (`0` if omitted).
---@param payload_opt? string | integer Optional payload string (interned into `ev.payload_hash`) or 64-bit integer.
---@return boolean
function host.emit_event(topic_str, actor_opt, payload_opt) end

--- Exports a synchronous host-mediated RPC handler callable by other plugins via `host.call_export`.
---@param fn_name string Canonical function name (`<= 1024` bytes).
---@param callback fun(payload: string): string | number | boolean | nil
---@return boolean
function host.export(fn_name, callback) end

--- Synchronously calls a host-mediated RPC handler exported by another plugin (no raw DLL pointers shared).
--- Returns `(ok, result_or_nil, status_str)` (`status_str`: `"ok"`, `"busy"`, `"not_found"`, `"invalid_handle"`, `"buffer_too_small"`, `"budget_exceeded"`, `"internal_error"`).
---@param plugin_id_or_hash string | integer Target plugin ID string or 64-bit `plugin_id_hash`.
---@param fn_name_or_hash string | integer Exported function name or 64-bit hash.
---@param payload_opt? string Optional UTF-8 payload (`<= 64 KiB`).
---@return boolean, string | nil, string
function host.call_export(plugin_id_or_hash, fn_name_or_hash, payload_opt) end

--- Returns `true` if `plugin_id_or_hash` currently has an active RPC export named `fn_name_or_hash`.
---@param plugin_id_or_hash string | integer
---@param fn_name_or_hash string | integer
---@return boolean
function host.has_export(plugin_id_or_hash, fn_name_or_hash) end

---@alias BackendCapability
---| '"game_commands"'    # The host can issue game natives at all (attached, single-player confirmed).
---| '"skeleton_pose"'    # Bone pose writes reach the game: `.bclip` playback, IK pins, 6-DoF effectors.
---| '"garment_category"' # Clothing categories can be removed, re-stated or swapped.
---| '"garment_state"'    # A bare garment slot state (`host.set_garment_state`) changes the game.
---| '"custom_body_draw"' # A bound custom-body mesh can be drawn.
---| '"world_probe"'      # World ray and sweep probes answer.
---| '"native_prompt"'    # Native game prompts can be registered.

--- Returns `true` if the live backend supports `capability` right now. The answer follows the game's
--- state and can change between callbacks. An unknown name returns `false` (never an error), and so does
--- any call made outside a hook callback (top-level script load, RPC export handlers).
---@param capability BackendCapability | string
---@return boolean
function host.supports(capability) end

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

--- Reads the current boolean value of a registered toggle item from `MenuHost`, or `nil` if missing/wrong kind.
---@param item_id string Canonical menu item ID.
---@return boolean | nil
function host.get_menu_toggle(item_id) end

--- Reads the current float value of a registered slider item from `MenuHost`, or `nil` if missing/wrong kind.
---@param item_id string Canonical menu item ID.
---@return number | nil
function host.get_menu_slider(item_id) end

--- Reads the current 0-based selected index of a registered choice item from `MenuHost`, or `nil` if missing/wrong kind.
---@param item_id string Canonical menu item ID.
---@return integer | nil
function host.get_menu_choice(item_id) end

--- Registers or updates a native RAGE prompt with Press/Release/Hold/Mash mode, entity binding, grouping, and visibility.
---@param id_str string Unique prompt identifier within this plugin.
---@param label string Display text shown on the native HUD prompt.
---@param opts? { scene_id?: string, input_hint?: string, priority?: integer, mode?: "press" | "release" | "hold" | "mash", hold_ms?: integer, mash_count?: integer, target_entity?: EntityHandle, group_id?: integer | string, tab_index?: integer, radius_m?: number, visible?: boolean, enabled?: boolean }
---@return boolean
function host.register_native_prompt(id_str, label, opts) end

--- Stages removing a registered interaction or native prompt (syncs native prompt deletion).
---@param id_str string Unique prompt identifier.
---@return boolean
function host.remove_prompt(id_str) end

--- Stages toggling visibility and enabled/disabled state for a registered prompt.
---@param id_str string Unique prompt identifier.
---@param visible boolean Whether the prompt is visible.
---@param enabled boolean Whether the prompt can be triggered.
---@return boolean
function host.set_prompt_state(id_str, visible, enabled) end

--- Stages injecting a native/custom RAGE game event (`u32` hash or string JOAAT-hashed lowercased) into the AI/shocking event bridge.
---@param event_hash integer | string Non-zero 32-bit event hash or canonical event name string.
---@param opts? { source_actor?: EntityHandle, target_actor?: EntityHandle, pos?: { x?: number, y?: number, z?: number } | number[], radius_m?: number }
---@return boolean
function host.inject_game_event(event_hash, opts) end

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

--- Activates or updates a physics-coupled Direct Touch spring grab on a bone (`bone_name`) inside an active scene.
---@param scene_handle SceneHandle
---@param actor_handle ActorHandle
---@param bone_name string Target bone name (e.g., `"SKEL_R_Hand"`).
---@param x number World target X (meters).
---@param y number World target Y (meters).
---@param z number World target Z (meters).
---@param stiffness_scale? number Optional stiffness multiplier (`> 0.0`, default `1.0`).
---@return boolean
function host.direct_touch_grab(scene_handle, actor_handle, bone_name, x, y, z, stiffness_scale) end

--- Releases an active Direct Touch grab handle so the bone damps smoothly back to rest pose.
---@param scene_handle SceneHandle
---@param actor_handle ActorHandle
---@param bone_name string Target bone name (e.g., `"SKEL_R_Hand"`).
---@return boolean
function host.direct_touch_release(scene_handle, actor_handle, bone_name) end

--- Injects a bounded linear impulse (`N*s`) onto an actor bone via the Direct Touch admittance solver.
---@param scene_handle SceneHandle
---@param actor_handle ActorHandle
---@param bone_name string Target bone name (e.g., `"SKEL_R_Hand"`).
---@param ix number World impulse X (N*s).
---@param iy number World impulse Y (N*s).
---@param iz number World impulse Z (N*s).
---@return boolean
function host.direct_touch_impulse(scene_handle, actor_handle, bone_name, ix, iy, iz) end

--- Creates or updates an XPBD distance tether binding an actor bone to a world anchor inside an active scene.
---@param scene_handle SceneHandle
---@param tether_id integer Caller-assigned tether identifier (`>= 0`).
---@param actor_handle ActorHandle
---@param bone_name string Bound bone name (e.g., `"SKEL_L_Hand"`).
---@param ax number World anchor X (meters).
---@param ay number World anchor Y (meters).
---@param az number World anchor Z (meters).
---@param max_length_m number Maximum tether length in meters (`>= 0.0`).
---@param compliance? number Optional XPBD compliance (`>= 0.0`, default `0.0`).
---@param unilateral_slack? boolean Optional unilateral slack toggle (default `true`).
---@param visual_rope_slot? integer Optional RAGE rope visual slot.
---@return boolean
function host.upsert_tether(scene_handle, tether_id, actor_handle, bone_name, ax, ay, az, max_length_m, compliance, unilateral_slack, visual_rope_slot) end

--- Removes an active XPBD tether constraint by `tether_id`.
---@param scene_handle SceneHandle
---@param tether_id integer Tether identifier (`>= 0`).
---@return boolean
function host.remove_tether(scene_handle, tether_id) end

--- Returns read-only live weather, wetness, lighting, interior, and ground material telemetry (`VS4`).
---@return { weather_hash: integer, precipitation: number, wetness: number, time_of_day_sec: integer, ambient_light: number, interior_id: integer, ground_material_hash: integer }
function host.get_environment() end

--- Triggers a NaturalMotion / Euphoria preset reaction with bounded duration (`1..=30000` ms) and stiffness (`0.0..=1.0`).
---@param actor_handle ActorHandle
---@param preset_str string
---@param duration_ms integer
---@param stiffness? number
---@return boolean
function host.trigger_euphoria(actor_handle, preset_str, duration_ms, stiffness) end

--- Applies a clamped linear physical impulse (`N*s`) onto an actor or specific bone (`VS4`).
---@param actor_handle ActorHandle
---@param ix number
---@param iy number
---@param iz number
---@param bone_name? string
---@return boolean
function host.apply_actor_impulse(actor_handle, ix, iy, iz, bone_name) end

--- Sets the active police/law wanted level (`0..=6`) (`VS4`).
---@param level integer
---@return boolean
function host.set_wanted_level(level) end

--- Emits a composable RAGE shocking event at `[x, y, z]` within `radius_m` (`VS4`).
---@param event_type_str string
---@param x number
---@param y number
---@param z number
---@param radius_m number
---@param source_actor? ActorHandle
---@return boolean
function host.emit_shocking_event(event_type_str, x, y, z, radius_m, source_actor) end

--- Instructs a ped to enter a reaction (`"flee"`, `"investigate"`, `"dialogue"`, `"calm"`, etc.) toward an optional target (`VS4`).
---@param actor_handle ActorHandle
---@param reaction_str string
---@param target_actor? ActorHandle
---@return boolean
function host.instruct_ped_reaction(actor_handle, reaction_str, target_actor) end

--- Returns the live player / world reputation (Honor) score (`-320..=320`).
---@return integer
function host.get_world_reputation() end

--- Adjusts the live player / world reputation (Honor) score by `delta` (`-1000..=1000`).
---@param delta integer
---@return boolean
function host.adjust_world_reputation(delta) end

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
--- Returns `false` and stages nothing when the live backend lacks `"garment_state"` (see `host.supports`).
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

--- Plays a standalone `.bclip` or native `dict:clip` directly on `actor_handle` with zero `manifest.toml` scene boilerplate.
--- Returns `false` and stages nothing when the live backend lacks what the clip needs: `"skeleton_pose"` for a
--- bare `.bclip` name, `"game_commands"` for a `dict:clip` / `dict|clip` reference (see `host.supports`).
---@param actor_handle EntityHandle
---@param clip_ref string Clip key/stem (e.g., `"floss"`) or native `"dict:clip"` / `"dict|clip"`.
---@param opts_opt? { looping?: boolean, rate?: number, blend_in_sec?: number, blend_out_sec?: number, bone_mask?: string | integer, additive?: boolean, duration_sec?: number }
---@return boolean
function host.play_clip(actor_handle, clip_ref, opts_opt) end

--- Stops a direct clip currently playing on `actor_handle`.
---@param actor_handle EntityHandle
---@param blend_out_sec_opt? number Optional override fade-out duration in seconds (`0` = immediate).
---@return boolean
function host.stop_clip(actor_handle, blend_out_sec_opt) end

--- Returns `true` if a direct clip (optionally matching `clip_filter_opt`) is currently playing on `actor_handle`.
---@param actor_handle EntityHandle
---@param clip_filter_opt? string Optional clip key/stem/dict:clip filter.
---@return boolean
function host.is_playing_clip(actor_handle, clip_filter_opt) end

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

--- Reads a normalized core meter (`"health"`, `"stamina"`, `"comfort"`, `"stress"`, `"engagement"`, or `0..=4`) for `actor_handle`, or `nil` if absent.
---@param actor_handle EntityHandle
---@param meter_id_or_name '"health"' | '"stamina"' | '"comfort"' | '"stress"' | '"engagement"' | 0 | 1 | 2 | 3 | 4
---@return number | nil
function host.get_core_meter(actor_handle, meter_id_or_name) end

--- Returns the current simulation world tick (`u64` bitcast to `i64`).
---@return integer
function host.get_world_tick() end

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
---@param mask_opt? integer `EmergencyReleaseMask` bitmask (default `0b101101` = release on dead, ragdoll, combat, or despawned).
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
-- Phase 3: 3D Spatial Audio, Virtual Radio, Per-Mod Settings/Storage & Console
-- ============================================================================

--- Stages playing a `.wav`/Ogg audio file or `[[audio_overrides]]` sound ID via the off-thread 3D mixer.
---@param path_or_id string Virtual path, pack-relative path, or overridden sound name.
---@param opts? { actor_handle?: EntityHandle, bone?: string, pos?: { x?: number, y?: number, z?: number } | number[], volume?: number, pitch?: number, looping?: boolean, bus?: "master" | "voice" | "sfx" | "radio" | "ambient", lipsync?: boolean }
---@return integer voice_id Non-zero handle on success (`0` on validation failure).
function host.play_audio(path_or_id, opts) end

--- Stages stopping an active audio voice returned by `host.play_audio`.
---@param voice_id integer
---@return boolean
function host.stop_audio(voice_id) end

--- Stages tuning the custom virtual radio station (pass `nil` or `""` to turn off).
---@param station_id_opt? string
---@return boolean
function host.set_radio_station(station_id_opt) end

--- Reads a typed setting from the plugin's per-mod `settings.toml` (`%LOCALAPPDATA%/Backlot/user/mods/<id>/settings.toml`).
---@param key string
---@return boolean | number | string | nil
function host.setting_get(key) end

--- Updates or clears (`nil`) a typed setting in the plugin's per-mod settings store.
---@param key string
---@param value boolean | number | string | nil
---@return boolean
function host.setting_set(key, value) end

--- Atomically flushes the plugin's per-mod `settings.toml` to disk.
---@return boolean
function host.setting_save() end

--- Reads a UTF-8 file relative to this plugin's sandboxed `files/` directory (`nil` if absent; rejects `..` traversal).
---@param rel_path string
---@return string | nil
function host.read_mod_file(rel_path) end

--- Atomically writes a UTF-8 file relative to this plugin's sandboxed `files/` directory (max `1 MiB`; rejects `..` traversal).
---@param rel_path string
---@param content string
---@return boolean
function host.write_mod_file(rel_path, content) end

--- Appends a formatted line to the in-game developer console scrollback.
---@param msg string
---@param level_opt? "debug" | "info" | "warn" | "error"
---@return boolean
function host.console_print(msg, level_opt) end

--- Registers a custom developer console command (`backlot:console_cmd:<name>` delivered to `on_custom_event`).
---@param name string Lowercase command name without whitespace.
---@param help_text_opt? string Help description listed by `help`.
---@return boolean
function host.register_console_command(name, help_text_opt) end

--- Enqueues a modal free-text input dialog (submitting triggers `"backlot:text_prompt_submitted"` on `on_custom_event`).
---@param prompt_id string
---@param title string
---@param opts? { placeholder?: string, initial_value?: string, max_len?: integer }
---@return boolean
function host.ask_text(prompt_id, title, opts) end

--- Retrieves the latest accepted user string submitted for `prompt_id`, or `nil` if not yet submitted.
---@param prompt_id string
---@return string | nil
function host.get_text_prompt_result(prompt_id) end

--- Ergonomic shorthand globals referencing `host.setting_*` and console/modal APIs.
---@type { get: fun(key: string): any, set: fun(key: string, value: any): boolean, save: fun(): boolean }
settings = nil

---@type { console: fun(msg: string, level_opt?: string): boolean, command: fun(name: string, help_text_opt?: string): boolean, ask_text: fun(prompt_id: string, title: string, opts?: table): boolean }
m = nil

-- ============================================================================
-- Optional Global Hook Callbacks (Define any subset in your `plugin.lua`)
-- ============================================================================

--- Called when a Backlot scene begins (`ev.scene_handle`, `ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_scene_start = nil

--- Called when a Backlot scene finishes or aborts (`ev.scene_handle`, `ev.actor_handle`).
---@type fun(ev: HookEventView): HookResult?
on_scene_end = nil

--- Reserved for intercepting a player input action (`ev.param_hash` = action hash). The runtime does not dispatch it yet.
---@type fun(ev: HookEventView): HookResult?
on_input_override = nil

--- Called once per simulation second (`1 Hz`) for ambient logic, meter updates, and periodic checks.
---@type fun(ev: HookEventView): HookResult?
on_tick_1hz = nil

--- Called when the player's L2 / interaction focus target changes (`ev.actor_handle` = focused actor, `0` when focus is lost).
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

--- Called when a bystander witnesses a flagged scene (`ev.scene_handle` = witness actor, `ev.actor_handle` = subject actor, `ev.param_hash` = tag hash).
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

--- Called before an actor damage event is applied (`v0.9+`). Mutate `ev.amount` / fields and return `"allow"`, `"modify"`, or `"cancel"`.
---@type fun(ev: MutableHookEventView): HookVerdict?
on_actor_damaged = nil

--- Called when melee impact occurs (`v0.9+`). Return `"allow"`, `"modify"`, or `"cancel"`.
---@type fun(ev: MutableHookEventView): HookVerdict?
on_melee_impact = nil

--- Called when a weapon is fired (`v0.9+`). Return `"allow"`, `"modify"`, or `"cancel"`.
---@type fun(ev: MutableHookEventView): HookVerdict?
on_weapon_fired = nil

--- Called when a new tracked entity enters `WorldSnapshot` (`ev.actor_handle`, `ev.param_hash` = model archetype hash, `v0.9+`).
---@type fun(ev: HookEventView): HookResult?
on_entity_created = nil

--- Called when a tracked entity leaves `WorldSnapshot` (`ev.actor_handle`, `v0.9+`).
---@type fun(ev: HookEventView): HookResult?
on_entity_removed = nil

--- Called when an AI/shocking/injected game event enters `EventInterceptionPipeline` (`v0.9+`). Mutate `ev` or return `"allow"`, `"modify"`, or `"cancel"`.
---@type fun(ev: MutableHookEventView): HookVerdict?
on_shocking_event = nil

--- Reserved for actor physical contact/bump impact events (`v0.10+`, VS4). Registrable; the runtime does not dispatch it yet.
---@type fun(ev: HookEventView): HookResult?
on_physical_impact = nil

--- Reserved world/witness/law/atmosphere event seam for custom NPC reaction packs (`v0.10+`, VS4). Registrable; the runtime does not dispatch it yet.
---@type fun(ev: HookEventView): HookResult?
on_world_event = nil
