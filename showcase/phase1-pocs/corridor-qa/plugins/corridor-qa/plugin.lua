-- Phase 1 PoC 5: 2-Actor Grounded Pelvis & Multi-Corridor Physics QA (`backlot.poc.corridor-qa`)
-- Triggers `pelvis_corridor_qa` via hotkey F5 (`0x74`), radial wheel slice, or BacklotMenu tab.
-- Pairs the player with the focused or nearest living NPC using curved pelvic waypoints,
-- multi-corridor arbitration (`pelvic_corridor` vs `oral_cavity`), region-scoped soft-tissue
-- springs, and live Tier 2 `DeformFieldPod` emission (press F9 to view 3D corridor wireframes).

local ACTION_HOTKEY = "poc.corridor_qa.toggle"
local HOTKEY_HASH = host.intern(ACTION_HOTKEY)
local RADIAL_ACTION = "action:corridor_qa"
local RADIAL_HASH = host.intern(RADIAL_ACTION)
local TAB_ID = "poc.corridor_qa.tab"
local ITEM_PLAY = "poc.corridor_qa.play"
local PLAY_HASH = host.intern(ITEM_PLAY)
local ITEM_SPEED = "poc.corridor_qa.speed"
local SPEED_HASH = host.intern(ITEM_SPEED)

-- ActorStateFlags disallow mask: IS_PLAYER(1) | IN_COMBAT(2) | RAGDOLL(4) | IN_VEHICLE(8) | DEAD(16) | DOWNED(32)
local DISALLOWED_TARGET_FLAGS = 63

local active_scene_handle = nil
local expected_scene_hash = nil
local desired_intensity = 0.5

host.register_menu_tab(TAB_ID, "Corridor QA PoC", 36)
host.register_menu_action(TAB_ID, ITEM_PLAY, "Start / Stop Pelvis Corridor QA (F5)", 10)
host.register_menu_slider(TAB_ID, ITEM_SPEED, "Cycle Pace", 0.5, 0.0, 1.0, 0.1, 20)
host.register_radial("poc.corridor_qa.radial", "social", RADIAL_ACTION, "Pelvis Corridor QA", 31)
host.register_hotkey(ACTION_HOTKEY, "Toggle Pelvis Corridor QA", 0x74, {}, false)

local function is_valid_npc_target(player, snap)
    if snap == nil or snap.actor_handle == nil or snap.actor_handle == 0 then
        return false
    end
    if snap.actor_handle == player then
        return false
    end
    if snap.in_scene then
        return false
    end
    if snap.health_norm ~= nil and snap.health_norm <= 0.05 then
        return false
    end
    if snap.flags ~= nil and (snap.flags & DISALLOWED_TARGET_FLAGS) ~= 0 then
        return false
    end
    return true
end

local function find_best_target(player)
    local lock_target = host.get_lock_on_target()
    if lock_target ~= nil and lock_target ~= 0 and lock_target ~= player then
        local lock_snap = host.query_actor(lock_target)
        if is_valid_npc_target(player, lock_snap) then
            return lock_target
        end
    end

    local p_snap = host.query_actor(player)
    if p_snap == nil or p_snap.pos == nil then
        return nil
    end
    local radius = tonumber(host.get_config("search_radius_m")) or 8.0
    local nearby = host.find_nearby_actors(p_snap.pos.x, p_snap.pos.y, p_snap.pos.z, radius)
    if nearby == nil then
        return nil
    end
    for i = 1, #nearby do
        local row = nearby[i]
        if is_valid_npc_target(player, row) then
            return row.actor_handle
        end
    end
    return nil
end

local function toggle_corridor_qa()
    local player = host.get_player()
    if player == nil or player == 0 then
        return false
    end
    if active_scene_handle ~= nil then
        host.queue_abort_scene(active_scene_handle)
        active_scene_handle = nil
        return true
    end

    local target = find_best_target(player)
    if target == nil then
        host.log("warn", "No living NPC within 8 m for Pelvis Corridor QA — walk closer to an NPC and press F5.")
        return false
    end

    local matches = host.query_scenes({
        tags = { "pelvis_qa" },
        min_roles = 2,
        max_roles = 2,
        anchor = "open_ground",
    })
    if #matches > 0 then
        expected_scene_hash = host.intern(matches[1].id)
        host.queue_trigger_scene(matches[1].id, { player, target }, "open_ground")
        host.log("info", "Starting Pelvis Corridor QA with target actor " .. tostring(target))
        return true
    end
    host.log("warn", "Scene backlot.poc.corridor-qa:pelvis_corridor_qa not loaded.")
    return false
end

function on_scene_start(ev)
    host.verify_view_epoch(ev.tick)
    if ev.actor_handle ~= 0 and (expected_scene_hash == nil or ev.param_hash == expected_scene_hash) then
        active_scene_handle = ev.scene_handle
        host.set_scene_intensity(ev.scene_handle, desired_intensity)
    end
    return "pass_through"
end

function on_scene_end(ev)
    host.verify_view_epoch(ev.tick)
    if active_scene_handle ~= nil and ev.scene_handle == active_scene_handle then
        active_scene_handle = nil
    end
    return "pass_through"
end

function on_hotkey(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == HOTKEY_HASH then
        if toggle_corridor_qa() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_radial_selected(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == RADIAL_HASH then
        if toggle_corridor_qa() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == PLAY_HASH then
        if toggle_corridor_qa() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_menu_change(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == SPEED_HASH and ev.value_f32 ~= nil then
        desired_intensity = ev.value_f32
        if active_scene_handle ~= nil then
            host.set_scene_intensity(active_scene_handle, desired_intensity)
        end
        return "handled"
    end
    return "pass_through"
end
