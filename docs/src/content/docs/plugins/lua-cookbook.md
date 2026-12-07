---
title: "Lua 5.4 Modder Cookbook"
description: "14 CI-tested, copy-pasteable Lua 5.4 plugin recipes for scenes, handoffs, meters, wearables, companions, corridors, mutable hooks, RPC, and native prompts."
---

> **SDK Version:** `v0.12` · **Per-Function API Signatures:** [Lua 5.4 API Reference](/plugins/lua-api-reference/) · **SDK & Sandbox Rules:** [Plugin SDK Guide](/plugins/plugin-sdk-guide/)

:::note[Offline `MockBridge` vs. In-Game Status]
Every recipe below passes `backlot-cli conformance` and runs in CI against Backlot's headless `MockBridge`. However, several live RDR2 subsystems are still `offline-only` today (cosave sidecars, `game_clock_sec`, `police_bolo`, `LETHAL_PENDING` / defeat handoffs, bare `set_garment_state`, and native damage events — see [Known Gaps](/contributing/roadmap/#known-gaps)). Check the status tag on each recipe before expecting it to fire in a live game session.
:::

## 1. Genre Cookbook: "Which Primitive Should I Use?"

Every recipe below uses **only APIs shipped in SDK v0.12 today** and passes `backlot-cli conformance`.

### Recipe 1: Dynamic Pack-Agnostic Scene Trigger (Social, Choreographed, or Combat)
*Status: `wired-but-unverified` (in-game) · Never hardcode another author's pack ID—query installed packs by tags and anchor so any compatible pack works automatically.*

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
*Status: `offline-only` in-game (`on_pre_death` / `on_consequence_resolve` require `LETHAL_PENDING`, currently set only on `MockBridge`) · Multiple defeat, arrest, and robbery mods can coexist cleanly using `set_lethal_interception` + `propose_consequence` + `set_pacified`.*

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
*Status: `wired-but-unverified` (`set_custom_meter` / `set_hud_meter` / `add_status_tag`) · Combine `set_custom_meter`, `add_status_tag`, and a `manifest.toml` `[[anim_layers]]` rule so injured or exhausted actors automatically limp/shiver without fighting active scenes.*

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
*Status: `offline-only` in-game (`get_police_bolo` and `get_wearables` flags are not yet populated by live capture) · Use `get_police_bolo`, `get_wearables`, and `set_wearable` so ditching a described hat/mask/jacket drops police recognition.*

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
*Status: `offline-only` in-game (`game_clock_sec` and `GTASIM1` cosave sidecars are not wired live yet; use `host.setting_*` for persistent config today) · Promote a memorable NPC to VIP so their profile never evicts, store custom state in cosave, and schedule an in-game clock callback.*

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
*Status: `wired-but-unverified` (`on_tick_sim` fires at 20 Hz in-game; `set_scene_intensity` affects playback progression) · Use `on_tick_sim` (`10,000` instruction budget) for responsive cooldowns or scene intensity ramping, keeping heavy ambient loops on `on_tick_1hz`.*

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
*Status: `wired-but-unverified` (scene telemetry) / `offline-only` (`on_consequence_resolve` handoff) · Use `host.get_contact_telemetry` to drive melee clinch pressure, `host.set_spring_bone_scale` for impact recoil, and `host.propose_consequence` when a grapple breaks.*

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
*Status: `wired-but-unverified` (corridor telemetry / jump) · `offline-only` (`garment_state` is unsupported in-game today, so guard it with `host.supports("garment_state")`)*

```lua
local contact_scene = 0
local saved_top_state = "worn"

function on_scene_start(ev)
    contact_scene = ev.scene_handle
    local player = host.get_player()
    if player and host.supports("garment_state") then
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
        if player and host.supports("garment_state") then
            local restore = host.get_save_data("prev_top_state") or saved_top_state
            host.set_garment_state(player, "top", restore)
        end
        contact_scene = 0
    end
    return "pass_through"
end
```

### Recipe 9: Body / Wardrobe Override Pack Integration
*Status: `wired-but-unverified` (`trace_anim_layers`) · `offline-only` (`bolo_match` and `garment_state` in-game) · Inspect live `[[anim_layers]]` traces alongside zero-code override packs (see [Body & Wardrobe Overrides](/animators/body-wardrobe-override-guide/)).*

```lua
function on_tick_1hz(ev)
    local player = host.get_player()
    if not player then return "pass_through" end

    local traces = host.trace_anim_layers(player)
    local wear = host.get_wearables(player)
    if wear and wear.bolo_match > 0.8 and host.supports("garment_state") then
        host.set_garment_state(player, "outerwear", "removed")
    end
    if #traces > 0 and traces[1].selected then
        host.set_save_data("active_body_layer", traces[1].layer_id)
    end
    return "pass_through"
end
```

### Recipe 10: Far-Actor Rendezvous + Approach Fallback (`on_approach_failed`)
*Status: `wired-but-unverified` (in-game) · Handle `on_approach_failed(ev)` when a far-actor Stage 1 approach times out or is blocked by geometry, emitting a clean fallback event and aborting the stalled scene.*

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

### Recipe 11: Native Hold Prompt + Live MCM Settings + Custom Event Injection
*Status: `wired-but-unverified` (`register_native_prompt` / `get_menu_*`) · `offline-only` (`inject_game_event` ends in a recording stub live today) · Combine `host.register_native_prompt` (`"hold"` mode attached to the lock-on NPC), live MCM menu getters, and `host.inject_game_event`.*

```lua
local PROMPT_GREET = "alerts:greet_npc"
local PROMPT_GREET_HASH = host.intern(PROMPT_GREET)

function on_tick_1hz(ev)
    local enabled = host.get_menu_toggle("alerts:enabled")
    if enabled == nil then enabled = true end
    local target = host.get_lock_on_target()
    if enabled and target then
        host.register_native_prompt(PROMPT_GREET, "Say Hello", {
            input_hint = "INPUT_CONTEXT",
            mode = "hold",
            hold_ms = 500,
            target_entity = target,
            priority = 60,
        })
    else
        host.remove_prompt(PROMPT_GREET)
    end
    return "pass_through"
end

function on_prompt_selected(ev)
    if ev.param_hash ~= PROMPT_GREET_HASH then return "pass_through" end
    local player = host.get_player()
    local target = host.get_lock_on_target()
    local radius = host.get_menu_slider("alerts:radius") or 20.0
    if player and target then
        host.inject_game_event("EVENT_SHOCKING_VISIBLE_WEAPON", {
            source_actor = player,
            target_actor = target,
            radius_m = radius,
        })
        return "handled"
    end
    return "pass_through"
end
```

### Recipe 12: Mutable Event Interception (`on_actor_damaged`)
*Status: `offline-only` in-game (`on_actor_damaged` has no live damage source yet; tested via `MockBridge` / `EventInterceptionPipeline`) · Scale incoming damage down or cancel friendly fire before resolution.*

```lua
function on_actor_damaged(ev)
    local player = host.get_player()
    if not player then return "allow" end

    -- Halve damage dealt to the player, or cancel self-inflicted hits
    if ev.target_actor == player then
        if ev.source_actor == player then
            return "cancel"
        end
        ev.amount = ev.amount * 0.5
        return "modify"
    end
    return "allow"
end
```

### Recipe 13: Synchronous Inter-Mod RPC (`host.export` / `host.call_export`)
*Status: `wired-but-unverified` (in-game RPC bus) · Expose a clean synchronous API to other Lua or C++/Rust plugins without sharing pointers or writing custom IPC.*

```lua
local PROVIDER_ID = "acme.needs_core"

host.export("get_fatigue_tier", function(payload)
    return "rested"
end)

function on_tick_1hz(ev)
    if host.has_export(PROVIDER_ID, "get_fatigue_tier") then
        local ok, tier, status = host.call_export(PROVIDER_ID, "get_fatigue_tier", "")
        if ok and tier then
            host.log("debug", "provider fatigue tier=" .. tier .. " status=" .. status)
        end
    end
    return "pass_through"
end
```

### Recipe 14: One-Line Direct Clip, 3D Audio & Per-Mod `settings.toml`
*Status: `wired-but-unverified` (`play_clip` guarded by `host.supports("skeleton_pose")` + persistent `host.setting_*` under `%LOCALAPPDATA%\Backlot\user\mods\<id>\settings.toml`) · Ideal for standalone emotes and voiced reactions with zero `manifest.toml` boilerplate.*

```lua
local EMOTE_KEY = "acme:wave"
local EMOTE_HASH = host.intern(EMOTE_KEY)

host.register_hotkey(EMOTE_KEY, "Wave Emote", 0x4A, { "ctrl" }, false) -- Ctrl+J

function on_hotkey(ev)
    if ev.param_hash ~= EMOTE_HASH then return "pass_through" end
    local player = host.get_player()
    if not player then return "pass_through" end

    local play_count = (host.setting_get("wave_count") or 0) + 1
    host.setting_set("wave_count", play_count)
    host.setting_save()

    if host.supports("skeleton_pose") then
        host.play_clip(player, "wave_friendly", { looping = false, blend_in_sec = 0.2 })
        host.play_audio("sfx/wave_chime.ogg", { actor_handle = player, volume = 0.8 })
        return "handled"
    end
    return "pass_through"
end
```

---

## 2. Verify Every Lua Plugin Before Launching the Game

Run the Backlot conformance suite locally (or let your AI coding agent run it with `--format json`):

```powershell
cargo run -p backlot-cli -- conformance path/to/your-plugin/plugin.lua --format json
```
