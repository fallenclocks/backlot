use std::{fs, path::Path, process::ExitCode};

use backlot_bridge::hash_canonical_str;
use backlot_sdk::{
    load_and_verify_native_plugin, pack_opaque_handle, validate_plugin_abi, HookDispatchContext,
    HookDispatcher, HookEvent, HookKind, HookResult, LuaPluginSandbox, PluginInfo, SdkStatus,
    ABI_MAJOR, ABI_MINOR, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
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
                        match (r1, r2, r3, r4, r5, r6) {
                            (Ok(s1), Ok(s2), Ok(s3), Ok(s4), Ok(s5), Ok(s6)) => report.push(Diagnostic {
                                code: "I0613".into(),
                                severity: Severity::Info,
                                path: Some(path.clone()),
                                field: None,
                                message: format!(
                                    "PASS: plugin callbacks executed cleanly (start={s1:?}, input={s2:?}, tick1hz={s3:?}, prompt={s4:?}, radial={s5:?}, menu={s6:?})"
                                ),
                                hint: None,
                            }),
                            (e1, e2, e3, e4, e5, e6) => report.push(Diagnostic {
                                code: "E0613".into(),
                                severity: Severity::Error,
                                path: Some(path.clone()),
                                field: None,
                                message: format!(
                                    "FAIL: plugin callback error (start={e1:?}, input={e2:?}, tick1hz={e3:?}, prompt={e4:?}, radial={e5:?}, menu={e6:?})"
                                ),
                                hint: None,
                            }),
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
