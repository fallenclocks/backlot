//! Versioned C-ABI (`extern "C"`) plugin contract, priority-ordered `HookDispatcher`,
//! deferred command staging, circuit breaker, and hardened Lua 5.4 (`mlua`) sandbox.

pub mod abi;
pub mod hooks;
pub mod loader;
pub mod lua_sandbox;

pub use abi::{
    pack_opaque_handle, unpack_opaque_handle, validate_plugin_abi, HookEvent, HookKind,
    HookResult, HostApiVTable, PluginInfo, SdkStatus, ABI_MAJOR, ABI_MINOR,
};
pub use hooks::{DeferredPluginAction, HookCallback, HookDispatchContext, HookDispatcher};
pub use loader::{load_and_verify_native_plugin, LoadedNativePluginSummary, NativeLoadError};
pub use lua_sandbox::{LuaPluginSandbox, LuaSandboxError};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_negotiation_rejects_major_mismatch_and_undersized_struct() {
        let name = b"test_plugin";
        let valid = PluginInfo {
            abi_major: ABI_MAJOR,
            abi_minor: ABI_MINOR,
            struct_size: std::mem::size_of::<PluginInfo>() as u32,
            plugin_id_hash: 0x1234,
            name_utf8: name.as_ptr(),
            name_len: name.len(),
        };
        assert_eq!(validate_plugin_abi(&valid), Ok(()));

        let bad_major = PluginInfo { abi_major: 99, ..valid };
        assert_eq!(validate_plugin_abi(&bad_major), Err(SdkStatus::AbiMismatch));

        let bad_minor = PluginInfo { abi_minor: ABI_MINOR + 1, ..valid };
        assert_eq!(validate_plugin_abi(&bad_minor), Err(SdkStatus::AbiMismatch));

        let tiny = PluginInfo { struct_size: 4, ..valid };
        assert_eq!(validate_plugin_abi(&tiny), Err(SdkStatus::AbiMismatch));
    }

    #[test]
    fn priority_chain_stops_on_handled_and_trips_circuit_breaker_on_panics() {
        let mut dispatcher = HookDispatcher::new(2);
        let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));

        let l1 = std::sync::Arc::clone(&log);
        dispatcher.register(
            HookKind::OnInputOverride,
            "panicking_plugin",
            1,
            100,
            Box::new(move |_, _| {
                l1.lock().unwrap().push("panic");
                panic!("simulated plugin crash");
            }),
        );

        let l2 = std::sync::Arc::clone(&log);
        dispatcher.register(
            HookKind::OnInputOverride,
            "martial_arts",
            2,
            50,
            Box::new(move |_, ctx| {
                l2.lock().unwrap().push("martial_arts");
                assert_eq!(ctx.queue_abort_scene(7), SdkStatus::Ok);
                assert_eq!(ctx.queue_abort_scene(999), SdkStatus::InvalidHandle);
                Ok(HookResult::Handled)
            }),
        );

        let l3 = std::sync::Arc::clone(&log);
        dispatcher.register(
            HookKind::OnInputOverride,
            "low_priority",
            3,
            10,
            Box::new(move |_, _| {
                l3.lock().unwrap().push("low_priority");
                Ok(HookResult::PassThrough)
            }),
        );

        let ev = HookEvent {
            kind: HookKind::OnInputOverride,
            _pad: 0,
            tick: 10,
            scene_handle: 7,
            actor_handle: pack_opaque_handle(1, 1),
            param_hash: 0,
        };
        let mut ctx = HookDispatchContext::new(vec![7]);

        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::Handled));
        assert!(!dispatcher.is_plugin_disabled(HookKind::OnInputOverride, "panicking_plugin"));
        assert_eq!(ctx.drain_actions().len(), 1);

        // Second consecutive panic trips circuit breaker for `panicking_plugin`.
        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::Handled));
        assert!(dispatcher.is_plugin_disabled(HookKind::OnInputOverride, "panicking_plugin"));

        // `low_priority` was never called because `martial_arts` returned Handled.
        let calls = log.lock().unwrap().clone();
        assert!(!calls.contains(&"low_priority"));
    }

    #[test]
    fn lua_sandbox_strips_os_io_and_enforces_instruction_budget() {
        let sandbox = LuaPluginSandbox::new("test_lua", 2 * 1024 * 1024, 5_000).unwrap();
        sandbox
            .load_script(
                r#"
                assert(os == nil, "os must be stripped")
                assert(io == nil, "io must be stripped")
                assert(debug == nil, "debug must be stripped")
                function on_scene_start(ev)
                    host.verify_view_epoch(ev.tick)
                    host.queue_abort_scene(ev.scene_handle)
                    return "handled"
                end
                function on_tick_1hz(ev)
                    while true do end
                end
                "#,
            )
            .unwrap();

        let mut ctx = HookDispatchContext::new(vec![42]);
        let ev_start = HookEvent {
            kind: HookKind::OnSceneStart,
            _pad: 0,
            tick: 5,
            scene_handle: 42,
            actor_handle: pack_opaque_handle(1, 1),
            param_hash: 0,
        };
        assert_eq!(sandbox.invoke_hook(&ev_start, &mut ctx), Ok(HookResult::Handled));
        assert_eq!(
            ctx.drain_actions(),
            vec![DeferredPluginAction::AbortScene { scene_id: 42 }]
        );

        // Infinite loop in `on_tick_1hz` must trip instruction budget cleanly.
        let ev_loop = HookEvent {
            kind: HookKind::OnTick1Hz,
            ..ev_start
        };
        assert_eq!(
            sandbox.invoke_hook(&ev_loop, &mut ctx),
            Err(SdkStatus::BudgetExceeded)
        );
    }

    #[test]
    fn lua_sandbox_blocks_require_load_pcall_preserves_64bit_hashes_and_rolls_back_errors() {
        let sandbox = LuaPluginSandbox::new("sec_lua", 2 * 1024 * 1024, 5_000).unwrap();
        let high_bit_hash = backlot_bridge::hash_canonical_str("needs:composure");
        assert_ne!(high_bit_hash & (1u64 << 63), 0);

        sandbox
            .load_script(
                r#"
                assert(require == nil, "require must be stripped")
                assert(load == nil, "load must be stripped")
                assert(pcall == nil, "pcall must be stripped")
                assert(xpcall == nil, "xpcall must be stripped")
                assert(string.find == nil and string.gsub == nil, "regex DoS funcs must be stripped")
                local METER_KEY = host.intern("needs:composure")
                function on_input_override(ev)
                    if ev.param_hash == METER_KEY then
                        return "handled"
                    end
                    return "pass_through"
                end
                function on_tick_1hz(ev)
                    host.queue_abort_scene(ev.scene_handle)
                    while true do end
                end
                "#,
            )
            .unwrap();

        let mut ctx = HookDispatchContext::new(vec![42]);
        let ev = HookEvent {
            kind: HookKind::OnInputOverride,
            _pad: 0,
            tick: 7,
            scene_handle: 42,
            actor_handle: pack_opaque_handle(1, 1),
            param_hash: high_bit_hash,
        };
        assert_eq!(sandbox.invoke_hook(&ev, &mut ctx), Ok(HookResult::Handled));

        let ev_fail = HookEvent {
            kind: HookKind::OnTick1Hz,
            ..ev
        };
        assert_eq!(sandbox.invoke_hook(&ev_fail, &mut ctx), Err(SdkStatus::BudgetExceeded));
        assert!(
            ctx.drain_actions().is_empty(),
            "staged abort must be discarded when Lua callback exceeds budget or errors"
        );
    }
}
