-- Starter event-driven Lua 5.4 plugin for `backlot-sdk` (`mlua` sandbox).
-- Test directly with:
--   cargo run -p backlot-cli -- conformance templates/sample-plugin-lua/plugin.lua --format json

local PLUGIN_ID = "acme.sample-lua-plugin"
local METER_KEY = host.intern("needs:composure")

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
    return "pass_through"
end
