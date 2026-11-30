-- Starter event-driven Lua 5.4 plugin for `backlot-sdk` v0.3 (`mlua` sandbox).
-- Test directly with:
--   cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json

local PLUGIN_ID = "acme.sample-lua-plugin"
local METER_KEY = host.intern("needs:composure")
local GREETING_MODE = host.get_config("greeting_mode") or "friendly"

host.register_prompt("acme.lua.prompt.greet", "scene:greeting", "Friendly Greeting", "E", 10)
host.register_radial("acme.lua.radial.wave", "social", "action:wave", "Wave Hello", 10)
host.set_hud_meter("acme.lua.meter.composure", "needs:composure", "Composure", 0.85, true)

host.register_menu_tab("acme.sample_lua.tab", "Sample Lua Mod", 10)
host.register_menu_toggle("acme.sample_lua.tab", "acme.lua.enable", "Enable Greeting", true, 20)
host.register_menu_slider("acme.sample_lua.tab", "acme.lua.scale", "Composure Scale", 0.85, 0.0, 1.0, 0.05, 10)

function on_scene_start(ev)
    -- Always verify transient event views are accessed in-tick.
    host.verify_view_epoch(ev.tick)
    -- Return "pass_through" so lower-priority additive plugins also run.
    return "pass_through"
end

function on_input_override(ev)
    host.verify_view_epoch(ev.tick)
    -- Example: intercept a specific param_hash and stop propagation.
    if ev.param_hash == METER_KEY then
        return "handled"
    end
    return "pass_through"
end

function on_tick_1hz(ev)
    host.verify_view_epoch(ev.tick)
    host.set_hud_meter("acme.lua.meter.composure", "needs:composure", "Composure", 0.85, true)
    return "pass_through"
end

function on_prompt_selected(ev)
    host.verify_view_epoch(ev.tick)
    if GREETING_MODE == "friendly" and ev.actor_handle ~= 0 then
        local snap = host.query_actor(ev.actor_handle)
        if snap ~= nil and snap.health_norm > 0.25 then
            host.queue_trigger_scene("scene:greeting", { ev.actor_handle }, nil)
            return "handled"
        end
    end
    return "pass_through"
end

function on_radial_selected(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end

function on_menu_action(ev)
    host.verify_view_epoch(ev.tick)
    return "pass_through"
end
