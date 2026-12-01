-- Phase 1 PoC 1: Free-Orbit Camera Controller (`backlot.poc.freecam`)
-- Uses F2 (`0x71`, avoiding RDR2's built-in F6 Photo Mode pause) or the BacklotMenu tab.

local ACTION_TOGGLE = "poc.freecam.toggle"
local ACTION_TOGGLE_HASH = host.intern(ACTION_TOGGLE)
local MENU_TAB = "poc.freecam.tab"
local MENU_ITEM_ENABLE = "poc.freecam.enabled"
local MENU_ITEM_FOV = "poc.freecam.fov"
local MENU_ITEM_SPEED = "poc.freecam.speed"
local PROMPT_ID = "poc.freecam.prompt"
local PROMPT_HASH = host.intern(PROMPT_ID)

local active_scene_handle = nil
local expected_scene_hash = nil

host.register_menu_tab(MENU_TAB, "Freecam PoC", 20)
host.register_menu_toggle(MENU_TAB, MENU_ITEM_ENABLE, "Freecam Active", false, 10)
host.register_menu_slider(MENU_TAB, MENU_ITEM_FOV, "Camera FOV", 65.0, 35.0, 110.0, 1.0, 20)
host.register_menu_slider(MENU_TAB, MENU_ITEM_SPEED, "Fly Speed", 4.0, 0.5, 25.0, 0.5, 30)
host.register_hotkey(ACTION_TOGGLE, "Toggle Freecam", 0x71, {}, false)
host.register_native_prompt(PROMPT_ID, "Toggle Freecam (F2)", {
    scene_id = "",
    input_hint = "F2",
    priority = 40,
    mode = "press",
    visible = true,
    enabled = true,
})

local function toggle_freecam()
    local player = host.get_player()
    if player == nil or player == 0 then
        return false
    end
    if active_scene_handle ~= nil then
        host.queue_abort_scene(active_scene_handle)
        active_scene_handle = nil
        host.emit_event("poc:freecam_state", player, "off")
        return true
    end
    local matches = host.query_scenes({
        tags = { "freecam" },
        min_roles = 1,
        max_roles = 1,
    })
    if #matches > 0 then
        expected_scene_hash = host.intern(matches[1].id)
        host.queue_trigger_scene(matches[1].id, { player }, "open_ground")
        host.emit_event("poc:freecam_state", player, "on")
        return true
    end
    return false
end

function on_scene_start(ev)
    host.verify_view_epoch(ev.tick)
    if ev.actor_handle ~= 0 and (expected_scene_hash == nil or ev.param_hash == expected_scene_hash) then
        active_scene_handle = ev.scene_handle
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
    if ev.param_hash == ACTION_TOGGLE_HASH then
        if toggle_freecam() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_prompt_selected(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == PROMPT_HASH then
        if toggle_freecam() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == host.intern(MENU_ITEM_ENABLE) then
        if toggle_freecam() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_tick_1hz(ev)
    host.verify_view_epoch(ev.tick)
    local fov = host.get_menu_slider(MENU_ITEM_FOV) or 65.0
    host.set_hud_meter("poc.freecam.hud_fov", "camera:fov", "Freecam FOV", (fov - 35.0) / 75.0, active_scene_handle ~= nil)
    return "pass_through"
end
