//! Versioned C-ABI (`extern "C"`) plugin contract, priority-ordered `HookDispatcher`,
//! deferred command staging, circuit breaker, and hardened Lua 5.4 (`mlua`) sandbox.

pub mod abi;
pub mod hooks;
pub mod loader;
pub mod lua_sandbox;
pub mod menu_manifest;
pub mod mod_storage;
pub mod plugin_dir;
pub mod plugin_manifest;
pub mod plugin_watcher;
pub mod rpc;
pub mod ui;

pub use abi::{
    pack_delta_us, pack_opaque_handle, unpack_delta_sec, unpack_opaque_handle, validate_plugin_abi,
    ActorQuerySnapshot, AppearanceSurfaceDesc, DirectTouchGrabDesc, DirectTouchImpulseDesc,
    HookEvent, HookKind, HookResult, HookVerdict, HostApiVTable, HotkeyDesc, HudMeterDesc,
    MenuItemDesc, MenuTabDesc, MicroSolveContext, MicroSolveHookDesc, MutableHookEvent,
    NativeHookFn, NativeMutableHookFn, NativePostIkFn, NativePreIkFn, NativeRpcFn,
    NativeSceneIntentFn, PlayClipDesc, PluginInfo, PreIkAlignmentHint, PromptDesc, RadialEntryDesc,
    SdkStatus, SocketPoseDesc, TriggerSceneDesc, XpbdTetherDesc, ABI_MAJOR, ABI_MINOR,
    INTERACT_FLAG_CONTACT_ANAL, INTERACT_FLAG_CONTACT_CHEST, INTERACT_FLAG_CONTACT_ORAL,
    INTERACT_FLAG_CONTACT_VAGINAL, INTERACT_FLAG_FOREPLAY_ONLY, INTERACT_FLAG_OVERRIDE_MICRO,
    INTERACT_FLAG_STRIP_LOWER, INTERACT_FLAG_STRIP_UPPER, MICRO_PHASE_GARMENT_CHANGE,
    MICRO_PHASE_SCENE_EXIT, MICRO_PHASE_STAGE_CHANGE, MICRO_PHASE_STAGE_ENTER, MICRO_PHASE_TICK,
    MIN_PLUGIN_INFO_SIZE_V0_1, PLAY_CLIP_FLAG_ADDITIVE_SET, PLAY_CLIP_FLAG_ADDITIVE_VAL,
    PLAY_CLIP_FLAG_LOOP_SET, PLAY_CLIP_FLAG_LOOP_VAL, XPBD_TETHER_FLAG_HAS_ROPE_SLOT,
    XPBD_TETHER_FLAG_UNILATERAL_SLACK,
};
pub use backlot_menu::{
    ConsoleCommandResult, ConsoleCommandSpec, ConsoleLine, DevConsoleState, HotkeyConflict,
    HotkeyRegistration, HotkeyRegistry, KeyChord, KeyModifiers, MenuHost, MenuSettingsSnapshot,
    PersistedMenuValue, TextPromptQueue, TextPromptRequest, TextPromptResult, BUILT_IN_COMMANDS,
};
pub use mod_storage::{
    sanitize_mod_dir_name, validate_mod_rel_path, ModSettingsStore, ModStorageError,
    MAX_MOD_FILE_BYTES, MAX_SETTINGS_KEYS,
};
pub use hooks::{
    ActorWearableSnapshot, AddressLookupTable, DeferredPluginAction, EntityTagEntry,
    EnvironmentQuerySnapshot, HookCallback, HookDiagnosticEvent, HookDispatchContext,
    HookDispatcher, HookProfileStats, HookQueryState, LayerTraceSummary, MutableHookCallback,
    PluginProfileStats, PoliceBoloQuery, SceneCatalogItem, VehicleQuerySnapshot,
};
pub use rpc::{
    RpcCallGuard, RpcHandler, RpcRegistry, MAX_RPC_DEPTH, MAX_RPC_PAYLOAD_BYTES,
};
pub use menu_manifest::{
    apply_menu_manifest, load_menu_manifest_bounded, load_menu_settings, save_menu_settings_atomic,
    HotkeyManifest, MenuItemManifest, MenuManifest, MenuManifestError, MenuTabManifest,
    MAX_MENU_MANIFEST_BYTES,
};
pub use loader::{
    load_and_verify_native_plugin, load_native_plugin_full, load_native_plugin_retained,
    load_native_plugin_with_env, load_native_plugin_with_env_and_rpc, load_native_plugin_with_ui,
    LoadedNativePlugin, LoadedNativePluginSummary, NativeLoadError,
};
pub use lua_sandbox::{
    verify_lua_sandbox_selftest, LuaPluginSandbox, LuaSandboxError, PluginLogEntry,
    DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET, DEFAULT_LUA_INSTRUCTION_BUDGET,
    DEFAULT_LUA_MEMORY_BYTES, DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET, MAX_IMPORT_BYTES,
    MAX_INTERN_KEY_LEN,
};
pub use plugin_dir::{
    discover_plugin_paths, load_plugins_from_dir, load_plugins_from_dir_filtered,
    load_plugins_from_dir_with_config, load_plugins_from_dir_with_env,
    load_plugins_from_dir_with_env_and_rpc, load_plugins_from_dir_with_storage, LoadedPluginRecord,
    LoadedPluginSet, PluginKind, PluginLoadFailure, PluginLoadFilter, MAX_LUA_SCRIPT_BYTES,
};
pub use plugin_manifest::{
    load_plugin_manifest_bounded, parse_plugin_manifest_toml, sort_manifested_plugins,
    PluginManifest, PluginManifestError, CAPABILITY_ON_FRAME, MAX_PLUGIN_MANIFEST_BYTES,
};
pub use plugin_watcher::PluginDirWatcher;
pub use ui::{
    HudMeterEntry, InteractionPrompt, PromptMode, RadialMenuEntry, UiRegistry, MAX_HUD_METERS,
    MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN, MAX_VISIBLE_MOD_PROMPTS_PER_PAGE,
    PROMPT_MORE_PAGE_ID_HASH,
};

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

        let ev = HookEvent::new(
            HookKind::OnInputOverride,
            10,
            7,
            pack_opaque_handle(1, 1),
            0,
        );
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
        let ev_start = HookEvent::new(
            HookKind::OnSceneStart,
            5,
            42,
            pack_opaque_handle(1, 1),
            0,
        );
        assert_eq!(sandbox.invoke_hook(&ev_start, &mut ctx), Ok(HookResult::Handled));
        assert_eq!(
            ctx.drain_actions(),
            vec![DeferredPluginAction::AbortScene { scene_id: 42 }]
        );

        // Infinite loop in `on_tick_1hz` must trip instruction budget cleanly.
        let ev_loop = HookEvent {
            kind: HookKind::OnTick1Hz as u32,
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
        let ev = HookEvent::new(
            HookKind::OnInputOverride,
            7,
            42,
            pack_opaque_handle(1, 1),
            high_bit_hash,
        );
        assert_eq!(sandbox.invoke_hook(&ev, &mut ctx), Ok(HookResult::Handled));

        let ev_fail = HookEvent {
            kind: HookKind::OnTick1Hz as u32,
            ..ev
        };
        assert_eq!(sandbox.invoke_hook(&ev_fail, &mut ctx), Err(SdkStatus::BudgetExceeded));
        assert!(
            ctx.drain_actions().is_empty(),
            "staged abort must be discarded when Lua callback exceeds budget or errors"
        );
    }

    #[test]
    fn abi_v010_accepts_v01_through_v010_and_rejects_v011() {
        let name = b"compat_plugin";
        let base = PluginInfo {
            abi_major: ABI_MAJOR,
            abi_minor: 1,
            struct_size: std::mem::size_of::<PluginInfo>() as u32,
            plugin_id_hash: 0xABCD,
            name_utf8: name.as_ptr(),
            name_len: name.len(),
        };
        for minor in 1..=ABI_MINOR {
            assert_eq!(
                validate_plugin_abi(&PluginInfo { abi_minor: minor, ..base }),
                Ok(())
            );
        }
        assert_eq!(
            validate_plugin_abi(&PluginInfo {
                abi_minor: ABI_MINOR + 1,
                ..base
            }),
            Err(SdkStatus::AbiMismatch)
        );
    }

    #[test]
    fn ui_registry_sorts_dedups_clamps_bounds_and_clears_plugin() {
        let mut reg = UiRegistry::default();

        // Reject invalid id_hash / empty label / oversized label.
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(0, 1, 10, "Wave", "E", 1)),
            crate::ui::UiSurfaceStatus::InvalidHandle
        );
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(1, 1, 10, String::new(), "E", 1)),
            crate::ui::UiSurfaceStatus::InvalidHandle
        );
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(
                1,
                1,
                10,
                "x".repeat(MAX_UI_LABEL_LEN + 1),
                "E",
                1
            )),
            crate::ui::UiSurfaceStatus::BufferTooSmall
        );

        // Priority descending + ascending id_hash tie-breaker, plus dedup by id_hash.
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(20, 100, 1, "Low", "E", 5)),
            crate::ui::UiSurfaceStatus::Ok
        );
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(10, 100, 1, "HighA", "F", 50)),
            crate::ui::UiSurfaceStatus::Ok
        );
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(15, 200, 1, "HighB", "G", 50)),
            crate::ui::UiSurfaceStatus::Ok
        );
        // Update id_hash=20 in place.
        assert_eq!(
            reg.register_prompt(InteractionPrompt::simple(20, 100, 1, "Updated", "R", 5)),
            crate::ui::UiSurfaceStatus::Ok
        );
        let prompts = reg.prompts();
        assert_eq!(prompts.len(), 3);
        assert_eq!(prompts[0].id_hash, 10);
        assert_eq!(prompts[1].id_hash, 15);
        assert_eq!(prompts[2].id_hash, 20);
        assert_eq!(prompts[2].label, "Updated");
        assert!(prompts[2].visible && prompts[2].enabled);

        assert!(reg.set_prompt_state(20, false, false));
        assert!(!reg.set_prompt_state(99999, true, true));
        let p20 = reg.prompts().into_iter().find(|p| p.id_hash == 20).unwrap();
        assert!(!p20.visible && !p20.enabled);
        assert!(reg.remove_prompt(20));
        assert!(!reg.remove_prompt(20));
        assert_eq!(reg.prompts().len(), 2);

        assert_eq!(
            reg.register_radial_entry(RadialMenuEntry {
                id_hash: 50,
                plugin_id_hash: 100,
                category_hash: 1,
                action_hash: 2,
                label: "RadialA".into(),
                priority: 10,
            }),
            crate::ui::UiSurfaceStatus::Ok
        );
        assert!(reg.remove_radial_entry(50));
        assert!(!reg.remove_radial_entry(50));

        // NaN / out-of-range meter value sanitization.
        assert_eq!(
            reg.set_hud_meter(HudMeterEntry {
                id_hash: 30,
                plugin_id_hash: 100,
                meter_key_hash: 77,
                label: "Composure".into(),
                value_norm: f32::NAN,
                visible: true,
            }),
            crate::ui::UiSurfaceStatus::Ok
        );
        assert_eq!(
            reg.set_hud_meter(HudMeterEntry {
                id_hash: 31,
                plugin_id_hash: 200,
                meter_key_hash: 78,
                label: "Focus".into(),
                value_norm: 1.75,
                visible: true,
            }),
            crate::ui::UiSurfaceStatus::Ok
        );
        let meters = reg.hud_meters();
        assert_eq!(meters.len(), 2);
        assert_eq!(meters[0].value_norm, 0.0);
        assert_eq!(meters[1].value_norm, 1.0);

        // Enforce MAX_HUD_METERS capacity.
        for i in 0..(MAX_HUD_METERS - 2) {
            assert_eq!(
                reg.set_hud_meter(HudMeterEntry {
                    id_hash: 1000 + i as u64,
                    plugin_id_hash: 300,
                    meter_key_hash: 99,
                    label: format!("M{i}"),
                    value_norm: 0.5,
                    visible: true,
                }),
                crate::ui::UiSurfaceStatus::Ok
            );
        }
        assert_eq!(
            reg.set_hud_meter(HudMeterEntry {
                id_hash: 9999,
                plugin_id_hash: 300,
                meter_key_hash: 99,
                label: "Overflow".into(),
                value_norm: 0.5,
                visible: true,
            }),
            crate::ui::UiSurfaceStatus::BudgetExceeded
        );

        // clear_plugin removes only matching plugin's entries.
        reg.clear_plugin(100);
        let remaining_prompts = reg.prompts();
        assert_eq!(remaining_prompts.len(), 1);
        assert_eq!(remaining_prompts[0].plugin_id_hash, 200);
        assert!(reg.hud_meters().iter().all(|m| m.plugin_id_hash != 100));
        assert!(reg.remove_hud_meter(31));
        assert!(!reg.remove_hud_meter(31));
    }

    #[test]
    fn lua_ui_registration_commits_on_success_and_rolls_back_on_error_or_budget() {
        // 1. Rollback on top-level load error.
        let sb_err = LuaPluginSandbox::new("lua_err", 2 * 1024 * 1024, 5_000).unwrap();
        let load_res = sb_err.load_script(
            r#"
            host.register_prompt("p_bad", "scene_a", "Should Rollback", "E", 10)
            error("boom during load")
            "#,
        );
        assert!(load_res.is_err());
        let mut ui_after_err = UiRegistry::default();
        sb_err.drain_ui_into(&mut ui_after_err);
        assert!(ui_after_err.prompts().is_empty());

        // 2. Commit on clean load_script and clean invoke_hook; rollback on budget trip.
        let sb = LuaPluginSandbox::new("lua_ok", 2 * 1024 * 1024, 5_000).unwrap();
        sb.load_script(
            r#"
            host.register_prompt("p1", "scene_greet", "Wave Hello", "E", 20)
            host.register_radial("r1", "social", "act_wave", "Wave", 15)
            host.set_hud_meter("m1", "needs:composure", "Composure", 0.65, true)

            function on_scene_start(ev)
                host.verify_view_epoch(ev.tick)
                host.set_hud_meter("m1", "needs:composure", "Composure", 0.90, true)
                return "pass_through"
            end

            function on_tick_1hz(ev)
                host.register_prompt("p_loop", "scene_greet", "Never Commit", "Q", 99)
                while true do end
            end
            "#,
        )
        .unwrap();

        let mut ui = UiRegistry::default();
        sb.drain_ui_into(&mut ui);
        assert_eq!(ui.prompts().len(), 1);
        assert_eq!(ui.radial_entries().len(), 1);
        assert_eq!(ui.hud_meters().len(), 1);
        assert!((ui.hud_meters()[0].value_norm - 0.65).abs() < f32::EPSILON);

        let mut ctx = HookDispatchContext::new(vec![1]);
        let ev_start = HookEvent::new(
            HookKind::OnSceneStart,
            1,
            1,
            pack_opaque_handle(1, 1),
            0,
        );
        assert_eq!(sb.invoke_hook(&ev_start, &mut ctx), Ok(HookResult::PassThrough));
        sb.drain_ui_into(&mut ui);
        assert!((ui.hud_meters()[0].value_norm - 0.90).abs() < f32::EPSILON);

        let ev_tick = HookEvent {
            kind: HookKind::OnTick1Hz as u32,
            ..ev_start
        };
        assert_eq!(
            sb.invoke_hook(&ev_tick, &mut ctx),
            Err(SdkStatus::BudgetExceeded)
        );
        sb.drain_ui_into(&mut ui);
        assert_eq!(
            ui.prompts().len(),
            1,
            "prompt staged before budget trip must be rolled back"
        );
    }

    #[test]
    fn load_plugins_from_dir_is_fault_isolated_and_wires_ui_and_hooks() {
        let base_dir = std::env::temp_dir().join(format!(
            "backlot_sdk_plugins_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base_dir);
        let sub_dir = base_dir.join("valid_pack");
        std::fs::create_dir_all(&sub_dir).unwrap();

        // Missing directory returns empty discovery cleanly.
        let missing = base_dir.join("does_not_exist");
        assert!(discover_plugin_paths(&missing).unwrap().is_empty());

        // Broken plugin in root directory.
        std::fs::write(
            base_dir.join("broken.lua"),
            "host.register_prompt('p_bad', 's', 'Broken', 'E', 1)\nerror('bad plugin')\n",
        )
        .unwrap();

        // Valid plugin in immediate subdirectory (depth = 1).
        std::fs::write(
            sub_dir.join("good.lua"),
            r#"
            host.register_prompt("p_good", "scene:wave", "Friendly Greeting", "E", 42)
            function on_l2_prompt(ev)
                host.verify_view_epoch(ev.tick)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut dispatcher = HookDispatcher::new(3);
        let set = load_plugins_from_dir(&base_dir, &mut dispatcher).unwrap();
        assert_eq!(set.failures.len(), 1);
        assert_eq!(set.failures[0].kind, PluginKind::Lua54);
        assert_eq!(set.loaded.len(), 1);
        assert_eq!(set.loaded[0].kind, PluginKind::Lua54);

        let prompts = set.ui.prompts();
        assert_eq!(prompts.len(), 1);
        assert_eq!(prompts[0].label, "Friendly Greeting");

        let ev = HookEvent::new(
            HookKind::OnL2Prompt,
            12,
            1,
            pack_opaque_handle(1, 1),
            0,
        );
        let mut ctx = HookDispatchContext::new(vec![1]);
        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::Handled));

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn lua_sandbox_strips_coroutine_and_rejects_gc_and_close_metamethods() {
        let sb = LuaPluginSandbox::new(
            "coro_gc_test",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();
        sb.load_script(
            r#"
            assert(coroutine == nil, "coroutine must be stripped")
            assert(warn == nil, "warn must be stripped")
            -- Normal metatables (without __gc or __close) still work.
            local t = setmetatable({ x = 1 }, { __index = function() return 42 end })
            assert(t.y == 42)
            "#,
        )
        .unwrap();

        // Reject `__gc` finalizer registration (and ensure dropping the failed sandbox never hangs).
        {
            let sb_gc = LuaPluginSandbox::new("gc_attack", DEFAULT_LUA_MEMORY_BYTES, 5_000).unwrap();
            let err = sb_gc.load_script(
                r#"
                local x = setmetatable({}, { __gc = function() while true do end end })
                "#,
            );
            assert!(err.is_err(), "__gc metamethod must be rejected");
        }

        // Reject `__close` finalizer registration.
        {
            let sb_close =
                LuaPluginSandbox::new("close_attack", DEFAULT_LUA_MEMORY_BYTES, 5_000).unwrap();
            let err = sb_close.load_script(
                r#"
                local x = setmetatable({}, { __close = function() while true do end end })
                "#,
            );
            assert!(err.is_err(), "__close metamethod must be rejected");
        }

        // Even if a script mutates a metatable to add `__close` after `setmetatable`,
        // the persistent instruction hook bounds execution during scope exit / VM drop.
        {
            let sb_late_close =
                LuaPluginSandbox::new("late_close_attack", DEFAULT_LUA_MEMORY_BYTES, 5_000)
                    .unwrap();
            let err = sb_late_close.load_script(
                r#"
                local mt = {}
                local obj = setmetatable({}, mt)
                mt.__close = function() while true do end end
                do
                    local _guard <close> = obj
                end
                "#,
            );
            assert!(matches!(err, Err(LuaSandboxError::BudgetExceeded { .. })));
        }
    }

    #[test]
    fn lua_event_view_rejects_stale_access_without_verify_view_epoch() {
        let sb = LuaPluginSandbox::new(
            "stale_ev_test",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();
        sb.load_script(
            r#"
            local stashed = nil
            function on_scene_start(ev)
                stashed = ev
                local _ = ev.scene_handle
                return "pass_through"
            end
            function on_tick_1hz(ev)
                -- Access stashed event from an earlier tick without calling verify_view_epoch.
                local _ = stashed.scene_handle
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        let mut ctx = HookDispatchContext::new(vec![1]);
        let ev1 = HookEvent::new(HookKind::OnSceneStart, 10, 1, pack_opaque_handle(1, 1), 0);
        assert_eq!(sb.invoke_hook(&ev1, &mut ctx), Ok(HookResult::PassThrough));

        let ev2 = HookEvent::new(HookKind::OnTick1Hz, 11, 1, pack_opaque_handle(1, 1), 0);
        assert_eq!(sb.invoke_hook(&ev2, &mut ctx), Err(SdkStatus::InternalError));
    }

    #[test]
    fn lua_sandbox_rejects_oversized_intern_and_ui_keys() {
        let sb = LuaPluginSandbox::new(
            "intern_len_test",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();

        let err_intern = sb.load_script(&format!(
            "local _ = host.intern(string.rep('a', {}))",
            MAX_INTERN_KEY_LEN + 1
        ));
        assert!(err_intern.is_err(), "oversized host.intern key must fail");

        let err_prompt_scene = sb.load_script(&format!(
            "host.register_prompt('ok_id', string.rep('s', {}), 'Label', 'E', 1)",
            MAX_INTERN_KEY_LEN + 1
        ));
        assert!(
            err_prompt_scene.is_err(),
            "oversized scene_id_str in register_prompt must fail"
        );

        let err_meter_key = sb.load_script(&format!(
            "host.set_hud_meter('ok_id', string.rep('m', {}), 'Meter', 0.5, true)",
            MAX_INTERN_KEY_LEN + 1
        ));
        assert!(
            err_meter_key.is_err(),
            "oversized meter_key_str in set_hud_meter must fail"
        );

        // Exactly MAX_INTERN_KEY_LEN succeeds.
        sb.load_script(&format!(
            "assert(host.intern(string.rep('k', {})) ~= 0)",
            MAX_INTERN_KEY_LEN
        ))
        .unwrap();
    }

    #[test]
    fn loaded_plugin_set_drains_dynamic_lua_ui_and_rejects_oversized_scripts() {
        let base_dir = std::env::temp_dir().join(format!(
            "backlot_sdk_dynamic_ui_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base_dir);
        std::fs::create_dir_all(&base_dir).unwrap();

        std::fs::write(
            base_dir.join("dynamic.lua"),
            r#"
            host.set_hud_meter("m_dyn", "needs:energy", "Energy", 0.25, true)
            function on_tick_1hz(ev)
                host.set_hud_meter("m_dyn", "needs:energy", "Energy", 0.75, true)
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        // Oversized `.lua` script (> MAX_LUA_SCRIPT_BYTES) must be rejected cleanly.
        let oversized = vec![b'-'; MAX_LUA_SCRIPT_BYTES + 16];
        std::fs::write(base_dir.join("oversized.lua"), oversized).unwrap();

        let mut dispatcher = HookDispatcher::new(3);
        let set = load_plugins_from_dir(&base_dir, &mut dispatcher).unwrap();
        assert_eq!(set.loaded.len(), 1);
        assert_eq!(set.failures.len(), 1);
        assert_eq!(set.failures[0].kind, PluginKind::Lua54);
        assert!(
            set.failures[0].error.contains("maximum allowed size"),
            "unexpected failure message: {}",
            set.failures[0].error
        );

        let mut ui = set.ui.clone();
        assert_eq!(ui.hud_meters().len(), 1);
        assert!((ui.hud_meters()[0].value_norm - 0.25).abs() < f32::EPSILON);

        let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 1, pack_opaque_handle(1, 1), 0);
        let mut ctx = HookDispatchContext::new(vec![1]);
        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::PassThrough));

        set.drain_lua_ui_into(&mut ui);
        assert_eq!(ui.hud_meters().len(), 1);
        assert!((ui.hud_meters()[0].value_norm - 0.75).abs() < f32::EPSILON);

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn dispatcher_and_lua_reject_invalid_hook_event_kind() {
        let mut dispatcher = HookDispatcher::new(3);
        let bad_ev = HookEvent {
            kind: 99,
            _pad: 0,
            tick: 1,
            scene_handle: 1,
            actor_handle: pack_opaque_handle(1, 1),
            param_hash: 0,
        };
        assert_eq!(bad_ev.hook_kind(), None);

        let mut ctx = HookDispatchContext::new(vec![1]);
        assert_eq!(
            dispatcher.dispatch(&bad_ev, &mut ctx),
            Err(SdkStatus::InvalidHandle)
        );

        let sb = LuaPluginSandbox::new(
            "bad_kind_lua",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();
        assert_eq!(
            sb.invoke_hook(&bad_ev, &mut ctx),
            Err(SdkStatus::InvalidHandle)
        );
    }

    #[test]
    fn lua_v03_menu_queries_triggers_and_selection_callbacks_work() {
        use backlot_menu::{MenuHost, MenuValue};
        use std::collections::BTreeMap;

        let mut cfg = BTreeMap::new();
        cfg.insert("greeting_mode".to_string(), "friendly".to_string());

        let sb = LuaPluginSandbox::with_plugin_dir_and_config(
            "v03_lua",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
            None,
            cfg,
        )
        .unwrap();

        sb.load_script(
            r#"
            assert(host.get_config("greeting_mode") == "friendly")
            assert(host.get_config("missing_key") == nil)
            host.register_menu_tab("tab.main", "V03 Tab", 10)
            host.register_menu_toggle("tab.main", "item.toggle", "Enable", true, 5)
            host.register_menu_slider("tab.main", "item.slider", "Scale", 0.5, 0.0, 1.0, 0.1, 4)
            host.register_menu_action("tab.main", "item.act", "Run Now", 3)

            function on_prompt_selected(ev)
                local snap = host.query_actor(ev.actor_handle)
                assert(snap ~= nil and snap.health_norm > 0.8)
                local meter = host.get_custom_meter(ev.actor_handle, "needs:composure")
                assert(meter ~= nil and meter > 0.5)
                host.queue_trigger_scene("scene:greet", { ev.actor_handle }, "anchor:bar")
                return "handled"
            end

            function on_radial_selected(ev)
                return "handled"
            end

            function on_menu_action(ev)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut menu = MenuHost::new();
        sb.drain_menu_into(&mut menu);
        assert_eq!(menu.tab_count(), 1);
        assert_eq!(menu.item_count(), 3);
        assert!(matches!(menu.items()[0].value, MenuValue::Toggle(true)));

        let actor = pack_opaque_handle(7, 1);
        let mut query = HookQueryState {
            world_tick: 55,
            ..HookQueryState::default()
        };
        query.actors.insert(
            actor,
            ActorQuerySnapshot {
                actor_handle: actor,
                health_norm: 0.95,
                stamina_norm: 0.80,
                in_scene: 0,
                flags: 0,
                region_hash: 123,
                pos_xyz: [1.0, 2.0, 3.0],
                _pad: 0,
            },
        );
        query.custom_meters.insert(
            (actor, backlot_bridge::hash_canonical_str("needs:composure")),
            0.75,
        );

        let mut ctx = HookDispatchContext::with_query_state(vec![1], query);
        let ev_prompt = HookEvent::new(HookKind::OnPromptSelected, 55, 0, actor, 11);
        assert_eq!(sb.invoke_hook(&ev_prompt, &mut ctx), Ok(HookResult::Handled));
        let actions = ctx.drain_actions();
        assert_eq!(
            actions,
            vec![DeferredPluginAction::TriggerSceneMulti {
                scene_hash: backlot_bridge::hash_canonical_str("scene:greet"),
                actor_handles: vec![actor],
                anchor_hash: backlot_bridge::hash_canonical_str("anchor:bar"),
            }]
        );

        let ev_radial = HookEvent::new(HookKind::OnRadialSelected, 56, 0, actor, 22);
        assert_eq!(sb.invoke_hook(&ev_radial, &mut ctx), Ok(HookResult::Handled));

        let ev_menu = HookEvent::new(HookKind::OnMenuAction, 57, 0, 0, 33);
        assert_eq!(sb.invoke_hook(&ev_menu, &mut ctx), Ok(HookResult::Handled));
    }

    #[test]
    fn lua_host_import_enforces_sandbox_and_rejects_traversal_and_cycles() {
        let base_dir = std::env::temp_dir().join(format!(
            "backlot_sdk_import_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base_dir);
        let plugin_dir = base_dir.join("my_plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(base_dir.join("outside.lua"), "return 99").unwrap();
        std::fs::write(plugin_dir.join("helper.lua"), "return { answer = 42 }").unwrap();
        std::fs::write(
            plugin_dir.join("cycle_a.lua"),
            "return host.import('cycle_b.lua')",
        )
        .unwrap();
        std::fs::write(
            plugin_dir.join("cycle_b.lua"),
            "return host.import('cycle_a.lua')",
        )
        .unwrap();

        let sb = LuaPluginSandbox::with_plugin_dir_and_config(
            "import_test",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
            Some(plugin_dir.clone()),
            std::collections::BTreeMap::new(),
        )
        .unwrap();

        // Valid relative import inside plugin_dir works.
        sb.load_script(
            r#"
            local h = host.import("helper.lua")
            assert(h.answer == 42)
            "#,
        )
        .unwrap();

        // Path traversal `..` is rejected.
        assert!(sb.load_script("host.import('../outside.lua')").is_err());
        // Absolute path is rejected.
        assert!(sb
            .load_script(&format!(
                "host.import('{}')",
                base_dir.join("outside.lua").display().to_string().replace('\\', "/")
            ))
            .is_err());
        // Circular import is rejected.
        assert!(sb.load_script("host.import('cycle_a.lua')").is_err());

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn plugin_manifest_sorts_dependencies_merges_config_and_wires_menu() {
        use backlot_menu::MenuHost;
        use std::collections::BTreeMap;

        let base_dir = std::env::temp_dir().join(format!(
            "backlot_sdk_manifest_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base_dir);
        let dep_dir = base_dir.join("beta_dep");
        let core_dir = base_dir.join("alpha_core");
        let disabled_dir = base_dir.join("gamma_disabled");
        std::fs::create_dir_all(&dep_dir).unwrap();
        std::fs::create_dir_all(&core_dir).unwrap();
        std::fs::create_dir_all(&disabled_dir).unwrap();

        std::fs::write(
            core_dir.join("plugin.toml"),
            r#"
id = "acme.core"
name = "Core"
version = "1.0.0"
entry = "main.lua"
[default_config]
mode = "default"
"#,
        )
        .unwrap();
        std::fs::write(
            core_dir.join("main.lua"),
            r#"
            assert(host.get_config("mode") == "overridden")
            host.register_menu_tab("tab.core", "Core Tab", 10)
            "#,
        )
        .unwrap();

        std::fs::write(
            dep_dir.join("plugin.toml"),
            r#"
id = "acme.dep"
name = "Dependent"
version = "1.0.0"
entry = "main.lua"
dependencies = ["acme.core"]
"#,
        )
        .unwrap();
        std::fs::write(
            dep_dir.join("main.lua"),
            r#"
            host.register_menu_action("tab.core", "act.dep", "Dep Action", 5)
            "#,
        )
        .unwrap();

        std::fs::write(
            disabled_dir.join("plugin.toml"),
            r#"
id = "acme.disabled"
name = "Disabled"
version = "1.0.0"
entry = "main.lua"
enabled = false
"#,
        )
        .unwrap();
        std::fs::write(disabled_dir.join("main.lua"), "error('must not run')").unwrap();

        let mut overrides = BTreeMap::new();
        overrides
            .entry("acme.core".to_string())
            .or_insert_with(BTreeMap::new)
            .insert("mode".to_string(), "overridden".to_string());

        let mut dispatcher = HookDispatcher::new(3);
        let mut menu = MenuHost::new();
        let mut set =
            load_plugins_from_dir_with_config(&base_dir, &mut dispatcher, &mut menu, &overrides)
                .unwrap();

        assert!(set.failures.is_empty(), "failures: {:?}", set.failures);
        assert_eq!(set.loaded.len(), 2);
        assert_eq!(set.loaded[0].name, "acme.core");
        assert_eq!(set.loaded[1].name, "acme.dep");
        assert_eq!(menu.tab_count(), 1);
        assert_eq!(menu.item_count(), 1);

        set.unload(&mut dispatcher);
        assert!(set.loaded.is_empty());

        let _ = std::fs::remove_dir_all(&base_dir);
    }

    #[test]
    fn menu_toml_settings_persistence_and_profiler_work() {
        let dir = std::env::temp_dir().join(format!("backlot_menu_toml_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let pdir = dir.join("acme_mod");
        std::fs::create_dir_all(&pdir).unwrap();

        std::fs::write(
            pdir.join("plugin.toml"),
            r#"id = "acme.menu_mod"
name = "Menu Mod"
version = "1.0.0"
entry = "main.lua"
kind = "lua"
"#,
        )
        .unwrap();
        std::fs::write(
            pdir.join("menu.toml"),
            r#"[tab]
id = "acme.tab"
title = "Acme Settings"
priority = 10

[[items]]
id = "acme.enabled"
label = "Enabled"
kind = "toggle"
default_bool = true

[[items]]
id = "acme.scale"
label = "Scale"
kind = "slider"
default_f32 = 1.5
min = 0.5
max = 3.0
step = 0.25

[[hotkeys]]
id = "acme.toggle_key"
label = "Toggle Acme"
vk = 0x74
modifiers = ["ctrl", "shift"]
"#,
        )
        .unwrap();
        std::fs::write(
            pdir.join("main.lua"),
            r#"function on_hotkey(ev)
  return "handled"
end
"#,
        )
        .unwrap();

        let mut dispatcher = HookDispatcher::new(3);
        let mut menu = MenuHost::new();
        let set = load_plugins_from_dir_with_config(
            &dir,
            &mut dispatcher,
            &mut menu,
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        assert!(set.failures.is_empty(), "{:?}", set.failures);
        assert_eq!(menu.tab_count(), 1);
        assert_eq!(menu.item_count(), 2);
        assert_eq!(set.hotkeys.len(), 1);

        let settings_path = dir.join("menu_settings.json");
        let item_id = backlot_plugin_abi::hash_canonical_str("acme.enabled");
        menu.set_toggle(item_id, false).unwrap();
        save_menu_settings_atomic(&settings_path, &menu, &set.hotkeys).unwrap();
        let loaded_snap = load_menu_settings(&settings_path).unwrap();
        assert_eq!(
            loaded_snap.item_values.get(&item_id),
            Some(&PersistedMenuValue::Toggle(false))
        );

        let ev = HookEvent::new(
            HookKind::OnHotkey,
            1,
            0,
            0,
            backlot_plugin_abi::hash_canonical_str("acme.toggle_key"),
        );
        let mut ctx = HookDispatchContext::default();
        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::Handled));
        let prof = dispatcher.profiler_snapshot();
        assert_eq!(prof.len(), 1);
        assert_eq!(prof[0].call_count, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tiered_tick_budgets_capability_gating_and_circuit_breaker_isolation() {
        // 1. Per-tier Lua instruction budgets: a ~15k-instruction loop passes OnTick1Hz (50k),
        //    trips OnTickSim (10k), while a ~5k-instruction loop passes OnTickSim (10k) and trips OnFrame (3k).
        let mut sb = LuaPluginSandbox::new(
            "tiered_budget_plugin",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();
        sb.set_allow_on_frame(true);
        sb.load_script(
            r#"
            last_sim_dt = 0.0
            last_frame_dt = 0.0
            function on_tick_1hz(ev)
                local s = 0
                for i = 1, 7000 do s = s + i end
                return "pass_through"
            end
            function on_tick_sim(ev)
                last_sim_dt = ev.delta_sec
                assert(math.abs(ev.delta_ms - 50.0) < 0.01, "expected 50ms delta_ms")
                assert(math.abs(host.get_delta_sec() - 0.05) < 0.001, "expected host.get_delta_sec")
                local s = 0
                for i = 1, 2500 do s = s + i end
                return "pass_through"
            end
            function on_frame(ev)
                last_frame_dt = ev.delta_sec
                local s = 0
                for i = 1, 2500 do s = s + i end
                return "pass_through"
            end
            "#,
        )
        .unwrap();

        assert_eq!(
            sb.instruction_budget_for_hook(HookKind::OnTick1Hz),
            DEFAULT_LUA_INSTRUCTION_BUDGET
        );
        assert_eq!(
            sb.instruction_budget_for_hook(HookKind::OnTickSim),
            DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET
        );
        assert_eq!(
            sb.instruction_budget_for_hook(HookKind::OnFrame),
            DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET
        );

        let mut ctx = HookDispatchContext::with_query_state(
            vec![],
            HookQueryState {
                delta_sec: 0.05,
                ..HookQueryState::default()
            },
        );
        let ev_1hz = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, pack_delta_us(1.0));
        assert_eq!(sb.invoke_hook(&ev_1hz, &mut ctx), Ok(HookResult::PassThrough));

        let ev_sim = HookEvent::new(HookKind::OnTickSim, 2, 0, 0, pack_delta_us(0.05));
        assert_eq!(sb.invoke_hook(&ev_sim, &mut ctx), Ok(HookResult::PassThrough));

        // Same 1200-iter loop exceeds OnFrame's 3,000 instruction cap.
        let ev_frame = HookEvent::new(HookKind::OnFrame, 3, 0, 0, pack_delta_us(1.0 / 60.0));
        assert_eq!(sb.invoke_hook(&ev_frame, &mut ctx), Err(SdkStatus::BudgetExceeded));

        // 2. Circuit breaker disables runaway on_tick_sim Lua plugin while healthy sibling keeps running,
        //    and has_active_listeners reflects live (non-disabled) listeners accurately.
        let mut dispatcher = HookDispatcher::new(2);
        assert!(!dispatcher.has_active_listeners(HookKind::OnTickSim));

        let runaway = std::sync::Arc::new(std::sync::Mutex::new(
            LuaPluginSandbox::new(
                "runaway_sim",
                DEFAULT_LUA_MEMORY_BYTES,
                DEFAULT_LUA_INSTRUCTION_BUDGET,
            )
            .unwrap(),
        ));
        runaway
            .lock()
            .unwrap()
            .load_script("function on_tick_sim(ev) while true do end end")
            .unwrap();
        let runaway_ref = std::sync::Arc::clone(&runaway);
        dispatcher.register(
            HookKind::OnTickSim,
            "runaway_sim",
            10,
            100,
            Box::new(move |ev, c| runaway_ref.lock().unwrap().invoke_hook(ev, c)),
        );

        let healthy_calls = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let healthy_ref = std::sync::Arc::clone(&healthy_calls);
        dispatcher.register(
            HookKind::OnTickSim,
            "healthy_sim",
            20,
            50,
            Box::new(move |_, _| {
                healthy_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(HookResult::PassThrough)
            }),
        );
        assert!(dispatcher.has_active_listeners(HookKind::OnTickSim));

        for t in 1..=3 {
            let ev = HookEvent::new(HookKind::OnTickSim, t, 0, 0, pack_delta_us(0.05));
            assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::PassThrough));
        }
        assert!(dispatcher.is_plugin_disabled(HookKind::OnTickSim, "runaway_sim"));
        assert!(!dispatcher.is_plugin_disabled(HookKind::OnTickSim, "healthy_sim"));
        assert_eq!(healthy_calls.load(std::sync::atomic::Ordering::Relaxed), 3);
        assert!(dispatcher.has_active_listeners(HookKind::OnTickSim));

        let sim_prof = dispatcher.hook_profiler_snapshot_for_kind(HookKind::OnTickSim);
        assert_eq!(sim_prof.len(), 2);
        let runaway_stats = sim_prof.iter().find(|s| s.plugin_id == "runaway_sim").unwrap();
        assert_eq!(runaway_stats.error_count, 2);
        assert!(runaway_stats.disabled);

        // Once the last active listener is unregistered, has_active_listeners returns false even though
        // the disabled hook remains in the chain.
        dispatcher.unregister_plugin(20);
        assert!(!dispatcher.has_active_listeners(HookKind::OnTickSim));
    }

    #[test]
    fn plugin_dir_registers_only_defined_callbacks_and_gates_lua_on_frame_capability() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_tiered_cap_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let p_default = dir.join("p_default");
        let p_frame = dir.join("p_frame");
        std::fs::create_dir_all(&p_default).unwrap();
        std::fs::create_dir_all(&p_frame).unwrap();

        // Plugin without capabilities: defines on_tick_1hz and on_frame; on_frame MUST NOT bind.
        std::fs::write(
            p_default.join("plugin.toml"),
            r#"
            id = "community.default_tick"
            name = "Default Tick Plugin"
            entry = "plugin.lua"
            "#,
        )
        .unwrap();
        std::fs::write(
            p_default.join("plugin.lua"),
            r#"
            function on_tick_1hz(ev) return "pass_through" end
            function on_frame(ev) error("on_frame must never run without capability") end
            "#,
        )
        .unwrap();

        let mut dispatcher = HookDispatcher::default();
        let mut menu = MenuHost::new();
        let set1 = load_plugins_from_dir_with_config(
            &dir,
            &mut dispatcher,
            &mut menu,
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        assert!(set1.failures.is_empty(), "{:?}", set1.failures);
        assert!(dispatcher.has_active_listeners(HookKind::OnTick1Hz));
        assert!(!dispatcher.has_active_listeners(HookKind::OnTickSim));
        assert!(!dispatcher.has_active_listeners(HookKind::OnFrame));

        // Now add a plugin that opts into capabilities = ["on_frame"] and defines on_tick_sim + on_frame.
        std::fs::write(
            p_frame.join("plugin.toml"),
            r#"
            id = "community.frame_optin"
            name = "Frame Opt-In Plugin"
            entry = "plugin.lua"
            capabilities = ["on_frame"]
            "#,
        )
        .unwrap();
        std::fs::write(
            p_frame.join("plugin.lua"),
            r#"
            function on_tick_sim(ev) return "handled" end
            function on_frame(ev) return "handled" end
            "#,
        )
        .unwrap();

        let mut dispatcher2 = HookDispatcher::default();
        let mut menu2 = MenuHost::new();
        let set2 = load_plugins_from_dir_with_config(
            &dir,
            &mut dispatcher2,
            &mut menu2,
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
        assert!(set2.failures.is_empty(), "{:?}", set2.failures);
        assert!(dispatcher2.has_active_listeners(HookKind::OnTickSim));
        assert!(dispatcher2.has_active_listeners(HookKind::OnFrame));

        let mut ctx = HookDispatchContext::default();
        let ev_sim = HookEvent::new(HookKind::OnTickSim, 1, 0, 0, pack_delta_us(0.05));
        let ev_frame = HookEvent::new(HookKind::OnFrame, 1, 0, 0, pack_delta_us(1.0 / 60.0));
        assert_eq!(dispatcher2.dispatch(&ev_sim, &mut ctx), Ok(HookResult::Handled));
        assert_eq!(dispatcher2.dispatch(&ev_frame, &mut ctx), Ok(HookResult::Handled));
        // Default plugin's forbidden on_frame did not fire or error.
        assert!(!dispatcher2.is_plugin_disabled(HookKind::OnFrame, "community.default_tick"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lua_top_level_register_hotkey_commits_on_load_and_rolls_back_on_error() {
        let sb = LuaPluginSandbox::new("hotkey_top_level", 2 * 1024 * 1024, 50_000).unwrap();

        // Failing chunk must discard top-level hotkey registrations.
        assert!(sb
            .load_script(
                r#"
                host.register_hotkey("acme.fail", "Fail Key", 0x4B, {"ctrl"}, false)
                error_nonexistent_fn()
                "#,
            )
            .is_err());
        let mut hk_empty = HotkeyRegistry::new();
        sb.drain_hotkeys_into(&mut hk_empty);
        assert!(hk_empty.is_empty());

        // Valid chunk must commit top-level hotkey and drain via load_plugins_from_dir_with_env.
        let dir = std::env::temp_dir().join(format!(
            "backlot_sdk_lua_hotkey_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("floss_hotkey.lua"),
            r#"
            host.register_hotkey("acme.floss", "Toggle Floss", 0x4B, {"ctrl"}, false)
            function on_hotkey(ev)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut dispatcher = HookDispatcher::default();
        let mut menu = MenuHost::new();
        let set = load_plugins_from_dir_with_env(
            &dir,
            &mut dispatcher,
            &mut menu,
            &std::collections::BTreeMap::new(),
            std::sync::Arc::new(AddressLookupTable::default()),
        )
        .unwrap();
        assert!(set.failures.is_empty(), "{:?}", set.failures);

        let triggered = set
            .hotkeys
            .dispatch_key_press(KeyChord::new(0x4B, KeyModifiers::CTRL.bits()));
        assert_eq!(triggered, vec![backlot_bridge::hash_canonical_str("acme.floss")]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hook_dispatcher_emits_diagnostics_and_last_error_on_error_panic_and_breaker() {
        let mut dispatcher = HookDispatcher::new(2);
        let hash_err = backlot_bridge::hash_canonical_str("err.mod");
        let hash_panic = backlot_bridge::hash_canonical_str("panic.mod");
        dispatcher.register(
            HookKind::OnTick1Hz,
            "err.mod",
            hash_err,
            10,
            Box::new(|_ev, ctx| {
                ctx.set_last_callback_error("lua stack: line 42 bad field");
                Err(SdkStatus::InternalError)
            }),
        );
        dispatcher.register(
            HookKind::OnTick1Hz,
            "panic.mod",
            hash_panic,
            5,
            Box::new(|_ev, _ctx| panic!("native panic inside callback")),
        );

        let mut ctx = HookDispatchContext::new(vec![]);
        let ev1 = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, 0);
        assert_eq!(dispatcher.dispatch(&ev1, &mut ctx), Ok(HookResult::PassThrough));
        let ev2 = HookEvent::new(HookKind::OnTick1Hz, 2, 0, 0, 0);
        assert_eq!(dispatcher.dispatch(&ev2, &mut ctx), Ok(HookResult::PassThrough));

        let diags = dispatcher.drain_diagnostics();
        assert_eq!(diags.len(), 4);
        assert_eq!(diags[0].level, "WARN");
        assert!(diags[0].message.contains("line 42"));
        assert!(!diags[0].circuit_breaker_tripped);
        assert_eq!(diags[2].level, "ERROR");
        assert!(diags[2].circuit_breaker_tripped);
        assert!(diags[2].message.contains("circuit breaker tripped"));
        assert!(diags[3].message.contains("native panic inside callback"));

        let prof = dispatcher.profiler_snapshot();
        let err_stats = prof.iter().find(|p| p.plugin_id == "err.mod").unwrap();
        assert_eq!(err_stats.last_error.as_deref(), Some("lua stack: line 42 bad field"));
        assert_eq!(err_stats.disabled_hooks, 1);
    }

    #[test]
    fn hook_dispatcher_tracks_active_plugin_veh_context_and_restores_on_exit() {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::Arc;

        let mut dispatcher = HookDispatcher::new(3);
        let expected_hash = backlot_bridge::hash_canonical_str("acme.veh-scope");
        let observed = Arc::new(AtomicU64::new(0));
        let observed_cb = Arc::clone(&observed);
        dispatcher.register(
            HookKind::OnTick1Hz,
            "acme.veh-scope",
            expected_hash,
            10,
            Box::new(move |_ev, _ctx| {
                observed_cb.store(backlot_bridge::active_veh_plugin_hash(), Ordering::SeqCst);
                assert_eq!(
                    backlot_bridge::resolve_veh_plugin_name(expected_hash).as_deref(),
                    Some("acme.veh-scope")
                );
                Ok(HookResult::PassThrough)
            }),
        );

        assert_eq!(backlot_bridge::thread_active_veh_plugin_hash(), 0);
        let mut ctx = HookDispatchContext::new(vec![]);
        let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, 0);
        assert_eq!(dispatcher.dispatch(&ev, &mut ctx), Ok(HookResult::PassThrough));
        assert_eq!(observed.load(Ordering::SeqCst), expected_hash);
        assert_eq!(backlot_bridge::thread_active_veh_plugin_hash(), 0);
    }
}
