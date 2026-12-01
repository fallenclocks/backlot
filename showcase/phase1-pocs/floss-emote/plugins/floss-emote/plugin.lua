-- Phase 1 PoC 2: Custom `.bclip` Floss Emote (`backlot.poc.floss`)
-- Triggers `floss_dance` via hotkey F7 (`0x76`), radial wheel slice, or BacklotMenu button.

local ACTION_HOTKEY = "poc.floss.toggle"
local HOTKEY_HASH = host.intern(ACTION_HOTKEY)
local RADIAL_ACTION = "action:floss"
local RADIAL_HASH = host.intern(RADIAL_ACTION)
local TAB_ID = "poc.floss.tab"
local ITEM_PLAY = "poc.floss.play"
local PLAY_HASH = host.intern(ITEM_PLAY)

local active_floss_handle = nil
local expected_scene_hash = nil

host.register_menu_tab(TAB_ID, "Floss Emote", 30)
host.register_menu_action(TAB_ID, ITEM_PLAY, "Play / Stop Floss (F7)", 10)
host.register_radial("poc.floss.radial", "emote", RADIAL_ACTION, "Floss Emote", 25)
host.register_hotkey(ACTION_HOTKEY, "Toggle Floss Emote", 0x76, {}, false)

local function toggle_floss()
    local player = host.get_player()
    if player == nil or player == 0 then
        return false
    end
    if active_floss_handle ~= nil then
        host.queue_abort_scene(active_floss_handle)
        active_floss_handle = nil
        return true
    end
    local matches = host.query_scenes({
        tags = { "emote" },
        min_roles = 1,
        max_roles = 1,
        anchor = "open_ground",
    })
    if #matches > 0 then
        expected_scene_hash = host.intern(matches[1].id)
        host.queue_trigger_scene(matches[1].id, { player }, "open_ground")
        return true
    end
    return false
end

function on_scene_start(ev)
    host.verify_view_epoch(ev.tick)
    if ev.actor_handle ~= 0 and (expected_scene_hash == nil or ev.param_hash == expected_scene_hash) then
        active_floss_handle = ev.scene_handle
    end
    return "pass_through"
end

function on_scene_end(ev)
    host.verify_view_epoch(ev.tick)
    if active_floss_handle ~= nil and ev.scene_handle == active_floss_handle then
        active_floss_handle = nil
    end
    return "pass_through"
end

function on_hotkey(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == HOTKEY_HASH then
        if toggle_floss() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_radial_selected(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == RADIAL_HASH then
        if toggle_floss() then
            return "handled"
        end
    end
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == PLAY_HASH then
        if toggle_floss() then
            return "handled"
        end
    end
    return "pass_through"
end
