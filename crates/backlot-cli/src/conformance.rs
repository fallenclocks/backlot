use std::{fs, path::Path, process::ExitCode};

use backlot_bridge::{hash_canonical_str, EntityHandle};
use backlot_sdk::{
    hooks::CorridorTelemetrySnapshot, load_and_verify_native_plugin, pack_delta_us,
    pack_opaque_handle, validate_plugin_abi, DeferredPluginAction, HookDispatchContext,
    HookDispatcher, HookEvent, HookKind, HookQueryState, HookResult, HookVerdict,
    LuaPluginSandbox, MutableHookEvent, PluginInfo, RpcRegistry, SdkStatus, ABI_MAJOR, ABI_MINOR,
    CAPABILITY_ON_FRAME, DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET, DEFAULT_LUA_INSTRUCTION_BUDGET,
    DEFAULT_LUA_MEMORY_BYTES, DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET,
};

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

fn is_native_lib(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".dylib") || lower.ends_with(".dll") || lower.ends_with(".so")
}

/// Verify host C-ABI layout, struct sizes, and optional Lua or compiled native plugin (`.dylib`/`.dll`/`.so`).
pub fn cmd_abi_check(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("abi-check");
    let target_path = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");

    let sample_name = b"host.self-check";
    let info = PluginInfo {
        abi_major: ABI_MAJOR,
        abi_minor: ABI_MINOR,
        struct_size: std::mem::size_of::<PluginInfo>() as u32,
        plugin_id_hash: hash_canonical_str("host.self-check"),
        name_utf8: sample_name.as_ptr(),
        name_len: sample_name.len(),
    };

    match validate_plugin_abi(&info) {
        Ok(()) => report.push(Diagnostic {
            code: "I0600".into(),
            severity: Severity::Info,
            path: Some("include/plugin_sdk.h".into()),
            field: None,
            message: format!(
                "C-ABI v{ABI_MAJOR}.{ABI_MINOR} verified (PluginInfo={}B, HookEvent={}B, HostApiVTable={}B)",
                std::mem::size_of::<PluginInfo>(),
                std::mem::size_of::<HookEvent>(),
                std::mem::size_of::<backlot_sdk::HostApiVTable>()
            ),
            hint: None,
        }),
        Err(status) => report.push(Diagnostic {
            code: "E0600".into(),
            severity: Severity::Error,
            path: Some("include/plugin_sdk.h".into()),
            field: None,
            message: format!("host ABI self-check failed: {status:?}"),
            hint: None,
        }),
    }

    if let Some(path) = target_path {
        if is_native_lib(path) {
            match load_and_verify_native_plugin(Path::new(path)) {
                Ok(summary) => report.push(Diagnostic {
                    code: "I0602".into(),
                    severity: Severity::Info,
                    path: Some(path.clone()),
                    field: None,
                    message: format!(
                        "native plugin `{}` loaded & initialized (ABI v{}.{}, struct={}B, hash=0x{:016x}, host_intern_calls={}, hooks={}, menu_tabs={}, menu_items={})",
                        summary.name,
                        summary.abi_major,
                        summary.abi_minor,
                        summary.struct_size,
                        summary.plugin_id_hash,
                        summary.intern_calls_during_init,
                        summary.hooks_registered,
                        summary.menu_tabs_registered,
                        summary.menu_items_registered
                    ),
                    hint: None,
                }),
                Err(e) => report.push(Diagnostic {
                    code: "E0602".into(),
                    severity: Severity::Error,
                    path: Some(path.clone()),
                    field: None,
                    message: format!("native plugin ABI verification failed: {e}"),
                    hint: Some("Verify `plugin_query_info` and `plugin_init` are exported with `extern \"C\"`.".into()),
                }),
            }
        } else {
            let plugin_dir = std::path::Path::new(path).parent().map(std::path::PathBuf::from);
            let mut config = std::collections::BTreeMap::new();
            if let Some(dir) = &plugin_dir {
                let manifest_path = dir.join("plugin.toml");
                if manifest_path.is_file() {
                    if let Ok(m) = backlot_sdk::load_plugin_manifest_bounded(&manifest_path) {
                        config = m.default_config;
                    }
                }
            }
            match fs::read_to_string(path) {
                Ok(src) => match LuaPluginSandbox::with_plugin_dir_and_config(
                    path.clone(),
                    DEFAULT_LUA_MEMORY_BYTES,
                    DEFAULT_LUA_INSTRUCTION_BUDGET,
                    plugin_dir,
                    config,
                )
                .and_then(|sb| sb.load_script(&src).map(|()| sb))
                {
                    Ok(_) => report.push(Diagnostic {
                        code: "I0601".into(),
                        severity: Severity::Info,
                        path: Some(path.clone()),
                        field: None,
                        message: "Lua 5.4 plugin loaded cleanly inside hardened sandbox".into(),
                        hint: None,
                    }),
                    Err(e) => report.push(Diagnostic {
                        code: "E0601".into(),
                        severity: Severity::Error,
                        path: Some(path.clone()),
                        field: None,
                        message: format!("Lua sandbox load failed: {e}"),
                        hint: Some(
                            "Ensure the script does not use stripped modules (os, io, debug, package, coroutine) or __gc/__close metamethods."
                                .into(),
                        ),
                    }),
                },
                Err(e) => report.push(Diagnostic {
                    code: "E0003".into(),
                    severity: Severity::Error,
                    path: Some(path.clone()),
                    field: None,
                    message: format!("failed to read plugin file: {e}"),
                    hint: None,
                }),
            }
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Automated SDK conformance suite testing ABI rejection, stale handle safety,
/// priority chaining (`Handled`/`PassThrough`), circuit breaking, Lua 5.4 sandboxing,
/// and optional user-supplied `.lua` or native `.dylib`/`.dll`/`.so` plugins.
pub fn cmd_conformance(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("conformance");
    let target_path = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");

    // 1. ABI mismatch rejection check
    let bad_info = PluginInfo {
        abi_major: ABI_MAJOR + 1,
        abi_minor: 0,
        struct_size: std::mem::size_of::<PluginInfo>() as u32,
        plugin_id_hash: 1,
        name_utf8: std::ptr::null(),
        name_len: 0,
    };
    if validate_plugin_abi(&bad_info) == Err(SdkStatus::AbiMismatch) {
        report.push(Diagnostic {
            code: "I0610".into(),
            severity: Severity::Info,
            path: None,
            field: Some("abi_mismatch".into()),
            message: "PASS: mismatched ABI major version rejected".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0610".into(),
            severity: Severity::Error,
            path: None,
            field: Some("abi_mismatch".into()),
            message: "FAIL: mismatched ABI major version was not rejected".into(),
            hint: None,
        });
    }

    // 2. Priority chaining + stale handle rejection + panic circuit breaker
    let mut dispatcher = HookDispatcher::new(1);
    dispatcher.register(
        HookKind::OnInputOverride,
        "faulty_high",
        1,
        100,
        Box::new(|_, _| panic!("conformance fault injection")),
    );
    dispatcher.register(
        HookKind::OnInputOverride,
        "handler_mid",
        2,
        50,
        Box::new(|_, ctx| {
            if ctx.queue_abort_scene(9999) != SdkStatus::InvalidHandle {
                return Err(SdkStatus::InternalError);
            }
            Ok(HookResult::Handled)
        }),
    );

    let ev = HookEvent::new(
        HookKind::OnInputOverride,
        1,
        1,
        pack_opaque_handle(1, 1),
        hash_canonical_str("needs:composure"),
    );
    let mut ctx = HookDispatchContext::new(vec![1]);
    let disp_ok = dispatcher.dispatch(&ev, &mut ctx) == Ok(HookResult::Handled)
        && dispatcher.is_plugin_disabled(HookKind::OnInputOverride, "faulty_high");
    if disp_ok {
        report.push(Diagnostic {
            code: "I0611".into(),
            severity: Severity::Info,
            path: None,
            field: Some("hook_chain".into()),
            message: "PASS: priority chaining, stale-handle rejection, and panic circuit breaker verified".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0611".into(),
            severity: Severity::Error,
            path: None,
            field: Some("hook_chain".into()),
            message: "FAIL: hook chain conformance check failed".into(),
            hint: None,
        });
    }

    // 3. Lua 5.4 sandbox hardening & budget check (stripped coroutine, __gc rejection, infinite loop trap)
    let budget_ok = LuaPluginSandbox::new("budget_test", DEFAULT_LUA_MEMORY_BYTES, 3_000)
        .and_then(|sb| {
            sb.load_script(
                r#"
                assert(coroutine == nil, "coroutine must be stripped")
                function on_tick_1hz(ev) while true do end end
                "#,
            )?;
            Ok(sb)
        })
        .is_ok_and(|sb| {
            let mut lctx = HookDispatchContext::new(vec![]);
            let lev = HookEvent {
                kind: HookKind::OnTick1Hz as u32,
                ..ev
            };
            sb.invoke_hook(&lev, &mut lctx) == Err(SdkStatus::BudgetExceeded)
        });
    let gc_rejected = LuaPluginSandbox::new("gc_test", DEFAULT_LUA_MEMORY_BYTES, 3_000)
        .is_ok_and(|sb| {
            sb.load_script("setmetatable({}, { __gc = function() end })")
                .is_err()
        });
    if budget_ok && gc_rejected {
        report.push(Diagnostic {
            code: "I0612".into(),
            severity: Severity::Info,
            path: None,
            field: Some("lua_budget".into()),
            message: "PASS: Lua 5.4 sandbox stripped coroutine, rejected __gc, and trapped runaway loop cleanly".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0612".into(),
            severity: Severity::Error,
            path: None,
            field: Some("lua_budget".into()),
            message: "FAIL: Lua 5.4 sandbox hardening or instruction-budget trap failed".into(),
            hint: None,
        });
    }

    // 3b. Tiered tick budgets (OnTickSim=10k, OnFrame=3k opt-in) & zero-listener circuit-breaker isolation
    let tiered_ok = LuaPluginSandbox::new(
        "tiered_conformance",
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
    )
    .and_then(|mut sb| {
        sb.set_allow_on_frame(true);
        sb.load_script(
            r#"
            function on_tick_sim(ev)
                local s = 0
                for i = 1, 2500 do s = s + i end
                return "pass_through"
            end
            function on_frame(ev)
                local s = 0
                for i = 1, 2500 do s = s + i end
                return "pass_through"
            end
            "#,
        )?;
        Ok(sb)
    })
    .is_ok_and(|sb| {
        let budgets_match =
            sb.instruction_budget_for_hook(HookKind::OnTickSim)
                == DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET
                && sb.instruction_budget_for_hook(HookKind::OnFrame)
                    == DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET;
        let mut tctx = HookDispatchContext::new(vec![]);
        let sim_ev = HookEvent::new(HookKind::OnTickSim, 10, 0, 0, pack_delta_us(0.05));
        let frame_ev = HookEvent::new(HookKind::OnFrame, 11, 0, 0, pack_delta_us(1.0 / 60.0));
        let sim_ok = sb.invoke_hook(&sim_ev, &mut tctx) == Ok(HookResult::PassThrough);
        let frame_tripped = sb.invoke_hook(&frame_ev, &mut tctx) == Err(SdkStatus::BudgetExceeded);

        let mut td = HookDispatcher::new(1);
        let sb_arc = std::sync::Arc::new(std::sync::Mutex::new(sb));
        td.register(
            HookKind::OnFrame,
            "tiered_conformance",
            99,
            0,
            Box::new(move |e, c| sb_arc.lock().unwrap().invoke_hook(e, c)),
        );
        let had_before = td.has_active_listeners(HookKind::OnFrame);
        let _ = td.dispatch(&frame_ev, &mut tctx);
        let disabled_after = td.is_plugin_disabled(HookKind::OnFrame, "tiered_conformance")
            && !td.has_active_listeners(HookKind::OnFrame);
        budgets_match && sim_ok && frame_tripped && had_before && disabled_after
    });
    if tiered_ok {
        report.push(Diagnostic {
            code: "I0615".into(),
            severity: Severity::Info,
            path: None,
            field: Some("tiered_ticks".into()),
            message: "PASS: OnTickSim (10k) and OnFrame (3k) instruction budgets, circuit breaker, and idle-listener tracking verified".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0615".into(),
            severity: Severity::Error,
            path: None,
            field: Some("tiered_ticks".into()),
            message: "FAIL: tiered tick budget or circuit-breaker conformance check failed".into(),
            hint: None,
        });
    }

    // 3c. Phase 4-5 Lua host.* APIs & transactional rollback on instruction-budget trip
    let phase45_ok = (|| -> bool {
        let Ok(mut sb) = LuaPluginSandbox::new(
            "phase45_conformance",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        ) else {
            return false;
        };
        sb.set_allow_on_frame(true);
        if sb
            .load_script(
                r#"
                function on_tick_1hz(ev)
                    local t = host.get_contact_telemetry(42, "mouth")
                    if t == nil then return "pass_through" end
                    if math.abs(t.depth_m - 0.12) > 1e-5 then return "pass_through" end
                    if math.abs(t.normalized_depth - 0.6) > 1e-5 then return "pass_through" end
                    if not t.entry_contact then return "pass_through" end

                    if not host.set_scene_phase_warp(42, "snap_apex") then return "pass_through" end
                    if host.set_scene_phase_warp(42, "invalid_warp") then return "pass_through" end

                    if not host.set_spring_bone_scale(42, 0.75) then return "pass_through" end
                    if host.set_spring_bone_scale(42, 0/0) then return "pass_through" end

                    if not host.jump_to_node(42, "n_best", { match_mode = "best_pose" }) then return "pass_through" end
                    if host.jump_to_node(42, "n_bad", { match_mode = "invalid_mode" }) then return "pass_through" end

                    if host.get_garment_state(ev.actor_handle, "outerwear") ~= "open" then return "pass_through" end
                    if not host.set_garment_state(ev.actor_handle, "outerwear", "removed") then return "pass_through" end
                    if not host.acquire_lease(ev.actor_handle, "appearance", 5, 10.0) then return "pass_through" end

                    return "handled"
                end

                function on_frame(ev)
                    -- Stage mutations before exceeding the 3k OnFrame instruction budget;
                    -- host must roll back all staged actions on BudgetExceeded.
                    host.set_scene_phase_warp(42, "snap_apex")
                    host.set_spring_bone_scale(42, 0.5)
                    host.jump_to_node(42, "n_rollback", { match_mode = "best_pose" })
                    host.set_garment_state(ev.actor_handle, "outerwear", "removed")
                    host.acquire_lease(ev.actor_handle, "appearance", 5, 10.0)
                    local acc = 0
                    for i = 1, 5000 do acc = acc + i end
                    return "handled"
                end
                "#,
            )
            .is_err()
        {
            return false;
        }

        let actor_handle = pack_opaque_handle(11, 2);
        let mut qs = HookQueryState::default();
        qs.corridor_telemetry.insert(
            (42, "mouth".to_string()),
            CorridorTelemetrySnapshot {
                depth_m: 0.12,
                normalized_depth: 0.6,
                radial_offset_m: [0.01, -0.02],
                radial_strain: 0.25,
                axial_velocity_mps: 0.45,
                entry_contact: true,
            },
        );
        qs.garment_states.insert((EntityHandle::new(11, 2), 3), 1);

        let mut ctx = HookDispatchContext::with_query_state(vec![42], qs.clone());
        let ev_ok = HookEvent::new(HookKind::OnTick1Hz, 1, 42, actor_handle, 0);
        if sb.invoke_hook(&ev_ok, &mut ctx) != Ok(HookResult::Handled) {
            return false;
        }
        let actions = ctx.drain_actions();
        let expected = vec![
            DeferredPluginAction::SetScenePhaseWarp {
                scene: 42,
                profile: 1,
            },
            DeferredPluginAction::SetSpringBoneScale {
                scene: 42,
                scale: 0.75,
            },
            DeferredPluginAction::JumpToSceneNode {
                scene_id: 42,
                node_id: "n_best".into(),
                match_mode: 1,
            },
            DeferredPluginAction::SetGarmentState {
                actor: EntityHandle::new(11, 2),
                slot: 3,
                state: 3,
            },
            DeferredPluginAction::AcquireLease {
                actor_handle,
                owner_hash: sb.plugin_id_hash(),
                scope: 5,
                priority: 5,
                ttl_sec: Some(10.0),
                emergency_mask: 0b101101,
            },
        ];
        if actions != expected {
            return false;
        }

        let mut rb_ctx = HookDispatchContext::with_query_state(vec![42], qs);
        let ev_trip = HookEvent::new(
            HookKind::OnFrame,
            2,
            42,
            actor_handle,
            pack_delta_us(1.0 / 60.0),
        );
        if sb.invoke_hook(&ev_trip, &mut rb_ctx) != Err(SdkStatus::BudgetExceeded) {
            return false;
        }
        rb_ctx.drain_actions().is_empty()
    })();
    if phase45_ok {
        report.push(Diagnostic {
            code: "I0616".into(),
            severity: Severity::Info,
            path: None,
            field: Some("phase4_5_lua_api_and_rollback".into()),
            message: "PASS: Phase 4-5 Lua host.* APIs and transactional rollback on instruction-budget trip verified".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0616".into(),
            severity: Severity::Error,
            path: None,
            field: Some("phase4_5_lua_api_and_rollback".into()),
            message: "FAIL: Phase 4-5 Lua host.* APIs or transactional rollback check failed".into(),
            hint: None,
        });
    }

    // 3d. SDK v0.9 sync RPC re-entrancy guard, mutable event hooks, play_clip & rollback
    let v09_ok = (|| -> bool {
        let rpc = std::sync::Arc::new(RpcRegistry::new());
        let p_a = hash_canonical_str("v09_conf_alpha");
        let p_b = hash_canonical_str("v09_conf_beta");
        let f_ping = hash_canonical_str("ping");
        let f_bounce = hash_canonical_str("bounce");
        if rpc.export(p_a, f_ping, std::sync::Arc::new(|req| Ok(format!("pong:{req}"))))
            != SdkStatus::Ok
        {
            return false;
        }
        let rpc_b = std::sync::Arc::clone(&rpc);
        if rpc.export(p_b, f_bounce, std::sync::Arc::new(move |req| rpc_b.call_export(p_a, f_ping, req)))
            != SdkStatus::Ok
        {
            return false;
        }
        {
            let _in_a = rpc.enter_plugin(p_a);
            if rpc.call_export(p_b, f_bounce, "x") != Err(SdkStatus::Busy) {
                return false;
            }
        }
        if rpc.call_export(p_b, f_bounce, "ok").as_deref() != Ok("pong:ok") {
            return false;
        }

        let mut sb = match LuaPluginSandbox::with_plugin_dir_config_and_rpc(
            "v09_conf_lua",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
            None,
            std::collections::BTreeMap::new(),
            std::sync::Arc::clone(&rpc),
        ) {
            Ok(s) => s,
            Err(_) => return false,
        };
        sb.set_allow_on_frame(true);
        if sb
            .load_script(
                r#"
                function on_tick_1hz(ev)
                    host.log("info", "conformance check")
                    if host.get_world_tick() ~= 77 then return "pass_through" end
                    local h = host.get_core_meter(ev.actor_handle, "health")
                    if not h or math.abs(h - 0.8) > 1e-5 then return "pass_through" end
                    if not host.is_playing_clip(ev.actor_handle, "floss") then return "pass_through" end
                    if not host.has_export("v09_conf_alpha", "ping") then return "pass_through" end
                    local ok, res = host.call_export("v09_conf_alpha", "ping", "lua")
                    if not ok or res ~= "pong:lua" then return "pass_through" end
                    if not host.play_clip(ev.actor_handle, "floss", { looping = true }) then return "pass_through" end
                    if not host.stop_clip(ev.actor_handle, 0.25) then return "pass_through" end
                    return "handled"
                end
                function on_actor_damaged(ev)
                    ev.amount = ev.amount * 0.5
                    return "modify"
                end
                function on_shocking_event(ev)
                    return "cancel"
                end
                function on_frame(ev)
                    host.play_clip(ev.actor_handle, "floss", { looping = false })
                    local acc = 0
                    for i = 1, 5000 do acc = acc + i end
                    return "handled"
                end
                "#,
            )
            .is_err()
        {
            return false;
        }

        let actor_handle = pack_opaque_handle(17, 1);
        let mut qs = HookQueryState {
            world_tick: 77,
            ..HookQueryState::default()
        };
        qs.actors.insert(
            actor_handle,
            backlot_sdk::ActorQuerySnapshot {
                actor_handle,
                health_norm: 0.8,
                stamina_norm: 0.9,
                in_scene: 0,
                flags: 0,
                region_hash: 0,
                pos_xyz: [0.0; 3],
                _pad: 0,
            },
        );
        qs.active_direct_clips
            .insert(actor_handle, "clips/floss.bclip".to_string());

        let mut ctx = HookDispatchContext::with_query_state(vec![], qs.clone());
        let ev1 = HookEvent::new(HookKind::OnTick1Hz, 77, 0, actor_handle, 0);
        if sb.invoke_hook(&ev1, &mut ctx) != Ok(HookResult::Handled) {
            return false;
        }
        if ctx.drain_actions().len() != 2 {
            return false;
        }
        let logs = sb.drain_logs();
        if logs.len() != 1 || logs[0].level != "INFO" || logs[0].message != "conformance check" {
            return false;
        }

        let mut mev = MutableHookEvent::new(
            HookKind::OnActorDamaged,
            78,
            1,
            0,
            actor_handle,
            actor_handle,
            [0.0; 3],
            0.0,
            0,
            40.0,
        );
        if sb.invoke_mutable_hook(&mut mev, &mut ctx) != Ok(HookVerdict::Modify)
            || (mev.amount - 20.0).abs() > 1e-5
        {
            return false;
        }

        let mut sev = MutableHookEvent::new(
            HookKind::OnShockingEvent,
            79,
            2,
            0,
            actor_handle,
            0,
            [0.0; 3],
            15.0,
            0,
            0.0,
        );
        if sb.invoke_mutable_hook(&mut sev, &mut ctx) != Ok(HookVerdict::Cancel) {
            return false;
        }

        let mut rb_ctx = HookDispatchContext::with_query_state(vec![], qs);
        let frame_ev = HookEvent::new(HookKind::OnFrame, 80, 0, actor_handle, pack_delta_us(1.0 / 60.0));
        sb.invoke_hook(&frame_ev, &mut rb_ctx) == Err(SdkStatus::BudgetExceeded)
            && rb_ctx.drain_actions().is_empty()
            && rpc.clear_owner(p_a) == 1
    })();
    if v09_ok {
        report.push(Diagnostic {
            code: "I0617".into(),
            severity: Severity::Info,
            path: None,
            field: Some("sdk_v09_rpc_mutable_and_play_clip".into()),
            message: "PASS: sync RPC Busy guard, mutable event hooks, direct play_clip APIs, and transactional rollback verified (feature set added in C-ABI v0.9)".into(),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0617".into(),
            severity: Severity::Error,
            path: None,
            field: Some("sdk_v09_rpc_mutable_and_play_clip".into()),
            message: "FAIL: sync RPC, mutable hook, or play_clip conformance check failed (feature set added in C-ABI v0.9)".into(),
            hint: None,
        });
    }

    // 4. Optional user-supplied native or Lua plugin verification
    if let Some(path) = target_path {
        if is_native_lib(path) {
            match load_and_verify_native_plugin(Path::new(path)) {
                Ok(summary) => report.push(Diagnostic {
                    code: "I0614".into(),
                    severity: Severity::Info,
                    path: Some(path.clone()),
                    field: Some("native_c_abi".into()),
                    message: format!(
                        "PASS: native binary `{}` passed C-ABI v{}.{} handshake & init (host_intern_calls={}, hooks={}, menu_tabs={}, menu_items={})",
                        summary.name,
                        summary.abi_major,
                        summary.abi_minor,
                        summary.intern_calls_during_init,
                        summary.hooks_registered,
                        summary.menu_tabs_registered,
                        summary.menu_items_registered
                    ),
                    hint: None,
                }),
                Err(e) => report.push(Diagnostic {
                    code: "E0614".into(),
                    severity: Severity::Error,
                    path: Some(path.clone()),
                    field: Some("native_c_abi".into()),
                    message: format!("FAIL: native plugin failed conformance: {e}"),
                    hint: None,
                }),
            }
        } else {
            let plugin_dir = std::path::Path::new(path).parent().map(std::path::PathBuf::from);
            let mut config = std::collections::BTreeMap::new();
            let mut allow_on_frame = false;
            if let Some(dir) = &plugin_dir {
                let manifest_path = dir.join("plugin.toml");
                if manifest_path.is_file() {
                    if let Ok(m) = backlot_sdk::load_plugin_manifest_bounded(&manifest_path) {
                        allow_on_frame = m.has_capability(CAPABILITY_ON_FRAME);
                        config = m.default_config;
                    }
                }
            }
            match fs::read_to_string(path) {
                Ok(src) => match LuaPluginSandbox::with_plugin_dir_and_config(
                    path.clone(),
                    DEFAULT_LUA_MEMORY_BYTES,
                    DEFAULT_LUA_INSTRUCTION_BUDGET,
                    plugin_dir,
                    config,
                )
                .and_then(|mut sb| {
                    sb.set_allow_on_frame(allow_on_frame);
                    sb.load_script(&src).map(|()| sb)
                })
                {
                    Ok(sb) => {
                        let mut pctx = HookDispatchContext::new(vec![1]);
                        let r1 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnSceneStart as u32,
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r2 = sb.invoke_hook(&ev, &mut pctx);
                        let r3 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnTick1Hz as u32,
                                param_hash: pack_delta_us(1.0),
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r4 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnPromptSelected as u32,
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r5 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnRadialSelected as u32,
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r6 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnMenuAction as u32,
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r7 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnTickSim as u32,
                                param_hash: pack_delta_us(0.05),
                                ..ev
                            },
                            &mut pctx,
                        );
                        let r8 = sb.invoke_hook(
                            &HookEvent {
                                kind: HookKind::OnFrame as u32,
                                param_hash: pack_delta_us(1.0 / 60.0),
                                ..ev
                            },
                            &mut pctx,
                        );
                        match (r1, r2, r3, r4, r5, r6, r7, r8) {
                            (
                                Ok(s1),
                                Ok(s2),
                                Ok(s3),
                                Ok(s4),
                                Ok(s5),
                                Ok(s6),
                                Ok(s7),
                                Ok(s8),
                            ) => report.push(Diagnostic {
                                code: "I0613".into(),
                                severity: Severity::Info,
                                path: Some(path.clone()),
                                field: None,
                                message: format!(
                                    "PASS: plugin callbacks executed cleanly (start={s1:?}, input={s2:?}, tick1hz={s3:?}, tick_sim={s7:?}, frame={s8:?}, prompt={s4:?}, radial={s5:?}, menu={s6:?})"
                                ),
                                hint: None,
                            }),
                            (e1, e2, e3, e4, e5, e6, e7, e8) => {
                                let last_err = sb.last_error();
                                let detail = last_err
                                    .as_deref()
                                    .map(|s| format!(" | last_error={s}"))
                                    .unwrap_or_default();
                                report.push(Diagnostic {
                                    code: "E0613".into(),
                                    severity: Severity::Error,
                                    path: Some(path.clone()),
                                    field: None,
                                    message: format!(
                                        "FAIL: plugin callback error (start={e1:?}, input={e2:?}, tick1hz={e3:?}, tick_sim={e7:?}, frame={e8:?}, prompt={e4:?}, radial={e5:?}, menu={e6:?}){detail}"
                                    ),
                                    hint: last_err,
                                });
                            }
                        }
                    }
                    Err(e) => report.push(Diagnostic {
                        code: "E0613".into(),
                        severity: Severity::Error,
                        path: Some(path.clone()),
                        field: None,
                        message: format!("FAIL: could not load Lua plugin: {e}"),
                        hint: None,
                    }),
                },
                Err(e) => report.push(Diagnostic {
                    code: "E0003".into(),
                    severity: Severity::Error,
                    path: Some(path.clone()),
                    field: None,
                    message: format!("failed to read plugin file: {e}"),
                    hint: None,
                }),
            }
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn conformance_builtin_and_sample_lua_pass() {
        assert_eq!(cmd_conformance(&[], OutputFormat::Json), ExitCode::SUCCESS);
        let sample_lua = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-plugin-lua/plugin.lua");
        let args = vec![sample_lua.display().to_string()];
        assert_eq!(cmd_conformance(&args, OutputFormat::Json), ExitCode::SUCCESS);
        assert_eq!(cmd_abi_check(&args, OutputFormat::Json), ExitCode::SUCCESS);
    }
}
