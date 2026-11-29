-- Flagship Living-World Showcase Plugin
-- Built 100% on Backlot's public Lua 5.4 SDK v0.3.

local RUMORS_ENABLED = host.get_config("rumors_enabled") or "true"
local HEAT_DECAY = 0.02

-- Register Pause Menu tab and settings via standalone `backlot-menu` bindings.
host.register_menu_tab("lw.tab", "Living World", 90)
host.register_menu_toggle("lw.tab", "lw.rumors", "District Rumors & Chronicle", RUMORS_ENABLED == "true", 10)
host.register_menu_slider("lw.tab", "lw.decay", "Regional Heat Decay", HEAT_DECAY, 0.0, 0.25, 0.01, 20)
host.register_menu_action("lw.tab", "lw.guide", "Open Welcome Guide", 30)

-- Register L2 prompt, radial wheel entries, and HUD meter.
local PROMPT_GREET_ID = "lw.prompt.greet"
local PROMPT_GREET_HASH = host.intern(PROMPT_GREET_ID)
local TRIGGER_GREET_HASH = host.intern("trigger:backlot.living-world:street_greeting_favor")
local RADIAL_GREET_HASH = host.intern("backlot.living-world:street_greeting_favor")
local RADIAL_CONFRONT_HASH = host.intern("backlot.living-world:tense_confrontation")

host.register_prompt(PROMPT_GREET_ID, "backlot.living-world:street_greeting_favor", "Greet & Check In", "E", 40)
host.register_radial("lw.radial.greet", "living_world", "backlot.living-world:street_greeting_favor", "Greet NPC", 40)
host.register_radial("lw.radial.confront", "living_world", "backlot.living-world:tense_confrontation", "Confront NPC", 30)
host.set_hud_meter("lw.meter.rep", "living_world:reputation", "District Standing", 0.72, true)

function on_scene_start(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end

function on_tick_1hz(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end

function on_prompt_selected(ev)
    host.verify_view_epoch(ev.tick)
    if (ev.param_hash == PROMPT_GREET_HASH or ev.param_hash == TRIGGER_GREET_HASH) and ev.actor_handle ~= 0 then
        host.queue_trigger_scene("backlot.living-world:street_greeting_favor", { ev.actor_handle }, "open_ground")
        return "handled"
    end
    return "pass_through"
end

function on_radial_selected(ev)
    host.verify_view_epoch(ev.tick)
    if ev.actor_handle == 0 then
        return "pass_through"
    end
    if ev.param_hash == RADIAL_GREET_HASH then
        host.queue_trigger_scene("backlot.living-world:street_greeting_favor", { ev.actor_handle }, "open_ground")
        return "handled"
    elseif ev.param_hash == RADIAL_CONFRONT_HASH then
        host.queue_trigger_scene("backlot.living-world:tense_confrontation", { ev.actor_handle }, "open_ground")
        return "handled"
    end
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end
