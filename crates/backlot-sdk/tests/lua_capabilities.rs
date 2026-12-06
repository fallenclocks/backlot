//! Lua `host.supports` and the `host.*` calls that answer `false` when the live backend
//! cannot perform what they would stage.

use backlot_bridge::{BridgeOp, Capability, CapabilitySet};
use backlot_sdk::{
    DeferredPluginAction, HookDispatchContext, HookEvent, HookKind, HookQueryState,
    LuaPluginSandbox, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
};

const ACTOR: u64 = (1u64 << 32) | 7;

fn sandbox(script: &str) -> LuaPluginSandbox {
    let sb = LuaPluginSandbox::new(
        "capability_probe",
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
    )
    .expect("create sandbox");
    sb.load_script(script).expect("load script");
    sb
}

fn query_with(live: Option<CapabilitySet>) -> HookQueryState {
    HookQueryState {
        live_capabilities: live,
        ..HookQueryState::default()
    }
}

/// Runs `on_tick_1hz` once and returns the context the callback staged into.
fn run_tick(sb: &LuaPluginSandbox, live: Option<CapabilitySet>) -> HookDispatchContext {
    let mut ctx = HookDispatchContext::with_query_state(vec![], query_with(live));
    let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, ACTOR, 0);
    sb.invoke_hook(&ev, &mut ctx).expect("invoke on_tick_1hz");
    ctx
}

fn saved(actions: &[DeferredPluginAction], wanted: &str) -> String {
    actions
        .iter()
        .find_map(|a| match a {
            DeferredPluginAction::SetPluginData { key, value, .. } if key == wanted => {
                Some(value.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("script did not save `{wanted}`"))
}

const SUPPORTS_SCRIPT: &str = r#"
    local at_load = host.supports("game_commands")
    function on_tick_1hz(ev)
        local names = {
            "game_commands", "skeleton_pose", "garment_category", "garment_state",
            "custom_body_draw", "world_probe", "native_prompt",
            "no_such_capability", "", "SKELETON_POSE",
        }
        local out = {}
        for i = 1, #names do
            out[#out + 1] = names[i] .. "=" .. tostring(host.supports(names[i]))
        end
        out[#out + 1] = "nil=" .. tostring(host.supports(nil))
        out[#out + 1] = "number=" .. tostring(host.supports(42))
        out[#out + 1] = "table=" .. tostring(host.supports({}))
        out[#out + 1] = "missing=" .. tostring(host.supports())
        out[#out + 1] = "at_load=" .. tostring(at_load)
        host.set_save_data("caps", table.concat(out, ","))
        return "handled"
    end
"#;

fn supports_answers(live: Option<CapabilitySet>) -> Vec<(String, bool)> {
    let sb = sandbox(SUPPORTS_SCRIPT);
    let mut ctx = run_tick(&sb, live);
    saved(&ctx.drain_actions(), "caps")
        .split(',')
        .map(|pair| {
            let (name, val) = pair.split_once('=').expect("name=value");
            (name.to_string(), val == "true")
        })
        .collect()
}

#[test]
fn host_supports_follows_the_live_backend_and_never_errors_on_unknown_names() {
    // Only two capabilities live: exactly those two answer true.
    let live = CapabilitySet::EMPTY
        .with(Capability::GameCommands)
        .with(Capability::SkeletonPose);
    for (name, supported) in supports_answers(Some(live)) {
        let expected = matches!(name.as_str(), "game_commands" | "skeleton_pose");
        assert_eq!(supported, expected, "host.supports(\"{name}\")");
    }

    // Every capability live: every known name is true; anything else stays false, including
    // a wrong-case name, a non-string argument, no argument, and the answer taken at load.
    for (name, supported) in supports_answers(Some(CapabilitySet::ALL)) {
        let known = Capability::from_name(&name).is_some();
        assert_eq!(supported, known, "host.supports(\"{name}\")");
    }

    // Backend attached but nothing usable (gate unknown or tripped): nothing is supported.
    for (name, supported) in supports_answers(Some(CapabilitySet::EMPTY)) {
        assert!(!supported, "host.supports(\"{name}\") with nothing live");
    }

    // A harness that publishes no backend state (conformance, offline sim) answers true for
    // known names so a plugin's happy path stays testable. Unknown names are still false.
    for (name, supported) in supports_answers(None) {
        let known = Capability::from_name(&name).is_some();
        assert_eq!(supported, known, "host.supports(\"{name}\") offline");
    }
}

const STAGING_SCRIPT: &str = r#"
    function on_tick_1hz(ev)
        local garment = host.set_garment_state(ev.actor_handle, "top", "open")
        local bclip = host.play_clip(ev.actor_handle, "floss")
        local native = host.play_clip(ev.actor_handle, "amb_misc:wave")
        host.set_save_data(
            "results",
            tostring(garment) .. "," .. tostring(bclip) .. "," .. tostring(native)
        )
        return "handled"
    end
"#;

fn count<F: Fn(&DeferredPluginAction) -> bool>(actions: &[DeferredPluginAction], f: F) -> usize {
    actions.iter().filter(|a| f(a)).count()
}

#[test]
fn garment_state_and_play_clip_return_false_and_stage_nothing_when_unsupported() {
    let sb = sandbox(STAGING_SCRIPT);

    // Natives reach the game, but there is no skeleton write path and no bare garment state.
    let live = CapabilitySet::EMPTY.with(Capability::GameCommands);
    let mut ctx = run_tick(&sb, Some(live));
    let actions = ctx.drain_actions();
    assert_eq!(saved(&actions, "results"), "false,false,true");
    assert_eq!(
        count(&actions, |a| matches!(a, DeferredPluginAction::SetGarmentState { .. })),
        0,
        "a refused garment state must not be staged"
    );
    let clips: Vec<&str> = actions
        .iter()
        .filter_map(|a| match a {
            DeferredPluginAction::PlayClip { clip_ref, .. } => Some(clip_ref.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(clips, ["amb_misc:wave"], "only the native clip is staged");
    // The refusals reach the dispatch context so the runtime can log each op once.
    let refused = ctx.take_refused_ops();
    assert!(refused.is_unsupported(BridgeOp::GarmentState));
    assert!(refused.is_unsupported(BridgeOp::BonePoseOverrides));
    assert!(ctx.take_refused_ops().is_empty(), "drained once");

    // Everything live: all three are staged and nothing is refused.
    let mut ctx = run_tick(&sb, Some(CapabilitySet::ALL));
    let actions = ctx.drain_actions();
    assert_eq!(saved(&actions, "results"), "true,true,true");
    assert_eq!(
        count(&actions, |a| matches!(a, DeferredPluginAction::SetGarmentState { .. })),
        1
    );
    assert_eq!(
        count(&actions, |a| matches!(a, DeferredPluginAction::PlayClip { .. })),
        2
    );
    assert!(ctx.take_refused_ops().is_empty());

    // Nothing live (gate not confirmed): even the native clip is refused.
    let mut ctx = run_tick(&sb, Some(CapabilitySet::EMPTY));
    let actions = ctx.drain_actions();
    assert_eq!(saved(&actions, "results"), "false,false,false");
    assert_eq!(
        count(&actions, |a| matches!(a, DeferredPluginAction::PlayClip { .. })),
        0
    );

    // Offline harness (no backend state published): the pre-v0.11 behaviour is unchanged.
    let mut ctx = run_tick(&sb, None);
    let actions = ctx.drain_actions();
    assert_eq!(saved(&actions, "results"), "true,true,true");
    assert!(ctx.take_refused_ops().is_empty());
}

#[test]
fn a_refusal_in_one_callback_does_not_leak_into_the_next() {
    let sb = sandbox(STAGING_SCRIPT);
    let mut first = run_tick(&sb, Some(CapabilitySet::EMPTY));
    assert!(!first.take_refused_ops().is_empty());
    let mut second = run_tick(&sb, Some(CapabilitySet::ALL));
    assert!(second.take_refused_ops().is_empty());
}
