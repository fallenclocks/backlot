-- Phase 1 PoC 3: Gameplay Sandbox (Money / Weapon / Vehicle / Shocking Event Interception)
-- Demonstrates live RAGE system bridging alongside sandboxed BacklotMenu actions + F8 (`0x77`).

local TAB_ID = "poc.sandbox.tab"
local ACTION_HOTKEY = "poc.sandbox.toggle"
local HOTKEY_HASH = host.intern(ACTION_HOTKEY)
local ITEM_SUPPRESS_WITNESS = "poc.sandbox.suppress_witness"
local ITEM_CASH_ADD = "poc.sandbox.cash_add"
local ITEM_GIVE_REVOLVER = "poc.sandbox.give_revolver"
local ITEM_SPAWN_COACH = "poc.sandbox.spawn_stagecoach"
local ITEM_INJECT_GUNSHOT = "poc.sandbox.inject_gunshot"
local ITEM_CASH_AMOUNT = "poc.sandbox.cash_dollars"

local HASH_CASH_ADD = host.intern(ITEM_CASH_ADD)
local HASH_GIVE_REVOLVER = host.intern(ITEM_GIVE_REVOLVER)
local HASH_SPAWN_COACH = host.intern(ITEM_SPAWN_COACH)
local HASH_INJECT_GUNSHOT = host.intern(ITEM_INJECT_GUNSHOT)

host.register_menu_tab(TAB_ID, "Gameplay Sandbox", 40)
host.register_menu_toggle(TAB_ID, ITEM_SUPPRESS_WITNESS, "Suppress Witness Alerts", false, 10)
host.register_menu_slider(TAB_ID, ITEM_CASH_AMOUNT, "Cash Adjustment ($)", 50.0, 5.0, 500.0, 5.0, 20)
host.register_menu_action(TAB_ID, ITEM_CASH_ADD, "Grant Story Cash", 30)
host.register_menu_action(TAB_ID, ITEM_GIVE_REVOLVER, "Give Cattleman Revolver", 40)
host.register_menu_action(TAB_ID, ITEM_SPAWN_COACH, "Spawn Stagecoach Nearby", 50)
host.register_menu_action(TAB_ID, ITEM_INJECT_GUNSHOT, "Inject Shocking Gunshot", 60)
host.register_hotkey(ACTION_HOTKEY, "Sandbox Quick Cash", 0x77, {}, false)

local function run_sandbox_action(action_name)
    local player = host.get_player()
    if player == nil or player == 0 then
        return false
    end
    local snap = host.query_actor(player)
    if action_name == "cash" then
        local dollars = host.get_menu_slider(ITEM_CASH_AMOUNT) or 50.0
        local cur = host.get_custom_meter(player, "sandbox:cash_bonus_total") or 0.0
        local next_total = math.min(1.0, cur + (dollars / 1000.0))
        host.set_custom_meter(player, "sandbox:cash_bonus_total", next_total, 0.0, 0.0, 1.0)
        host.set_save_data("last_cash_grant", tostring(math.floor(dollars)))
        host.emit_event("sandbox:money_delta", player, "grant_cash")
        return true
    elseif action_name == "weapon" then
        host.emit_event("sandbox:give_weapon", player, "WEAPON_REVOLVER_CATTLEMAN")
        return true
    elseif action_name == "vehicle" then
        host.emit_event("sandbox:spawn_vehicle", player, "stagecoach01x")
        return true
    elseif action_name == "gunshot" and snap ~= nil then
        host.inject_game_event("EVENT_SHOCKING_GUNSHOT_FIRED", {
            source_actor = player,
            pos = { snap.pos.x, snap.pos.y, snap.pos.z },
            radius_m = 25.0,
        })
        host.emit_event("sandbox:shocking_event", player, "EVENT_SHOCKING_GUNSHOT_FIRED")
        return true
    end
    return false
end

function on_hotkey(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == HOTKEY_HASH then
        if run_sandbox_action("cash") then
            return "handled"
        end
    end
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    if ev.param_hash == HASH_CASH_ADD then
        run_sandbox_action("cash")
        return "handled"
    elseif ev.param_hash == HASH_GIVE_REVOLVER then
        run_sandbox_action("weapon")
        return "handled"
    elseif ev.param_hash == HASH_SPAWN_COACH then
        run_sandbox_action("vehicle")
        return "handled"
    elseif ev.param_hash == HASH_INJECT_GUNSHOT then
        run_sandbox_action("gunshot")
        return "handled"
    end
    return "pass_through"
end

function on_input_override(ev)
    host.verify_view_epoch(ev.tick)
    local suppress = host.get_menu_toggle(ITEM_SUPPRESS_WITNESS) or false
    if suppress and ev.param_hash == host.intern("witness:alert") then
        return "handled"
    end
    return "pass_through"
end

function on_custom_event(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end

function on_tick_1hz(ev)
    host.verify_view_epoch(ev.tick)
    local player = host.get_player()
    if player ~= nil and player ~= 0 then
        local total = host.get_custom_meter(player, "sandbox:cash_bonus_total") or 0.0
        host.set_hud_meter("poc.sandbox.hud", "sandbox:cash_bonus_total", "Sandbox Bonus", total, total > 0.0)
    end
    return "pass_through"
end
