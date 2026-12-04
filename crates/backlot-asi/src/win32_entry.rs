#![allow(unsafe_code)]

use core::{
    ffi::c_void,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

#[link(name = "kernel32")]
extern "system" {
    fn DisableThreadLibraryCalls(hinst_dll: *mut c_void) -> i32;
    fn GetModuleHandleExW(
        dw_flags: u32,
        lp_module_name: *const c_void,
        ph_module: *mut *mut c_void,
    ) -> i32;
    fn CreateThread(
        lp_thread_attributes: *mut c_void,
        dw_stack_size: usize,
        lp_start_address: unsafe extern "system" fn(*mut c_void) -> u32,
        lp_parameter: *mut c_void,
        dw_creation_flags: u32,
        lp_thread_id: *mut u32,
    ) -> *mut c_void;
    fn CloseHandle(h_object: *mut c_void) -> i32;
}

const DLL_PROCESS_DETACH: u32 = 0;
const DLL_PROCESS_ATTACH: u32 = 1;
const GET_MODULE_HANDLE_EX_FLAG_PIN: u32 = 0x0000_0001;
const GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS: u32 = 0x0000_0004;

static ATTACH_ONCE: AtomicBool = AtomicBool::new(false);
static DLL_HINSTANCE: AtomicUsize = AtomicUsize::new(0);
static SH_UNREGISTER_FN: AtomicUsize = AtomicUsize::new(0);

struct FiberBootstrapContext {
    game_root: PathBuf,
    exe_name: String,
    wait_fn: backlot_native::scripthook_rdr2::FnScriptWait,
}

static FIBER_BOOTSTRAP_CTX: OnceLock<Mutex<Option<FiberBootstrapContext>>> = OnceLock::new();

/// Windows DLL entry point. Strictly loader-lock-safe: performs zero heap allocations,
/// acquires no mutexes, and never loads libraries or spawns Rust `std::thread`s.
///
/// # Safety
/// Must only be invoked by the Windows loader according to the `DllMain` ABI contract,
/// with `hinst_dll` pointing to the loaded module image base.
#[no_mangle]
#[allow(non_snake_case)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: *mut c_void,
    fdw_reason: u32,
    lpv_reserved: *mut c_void,
) -> i32 {
    match fdw_reason {
        DLL_PROCESS_ATTACH => {
            let _ = DisableThreadLibraryCalls(hinst_dll);
            if ATTACH_ONCE
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                let mut pinned: *mut c_void = core::ptr::null_mut();
                let pinned_ok = GetModuleHandleExW(
                    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                    DllMain as *const c_void,
                    &mut pinned,
                ) != 0;
                if pinned_ok {
                    DLL_HINSTANCE.store(hinst_dll as usize, Ordering::Release);
                    crate::LIFECYCLE.reset_shutdown_flag();
                    let handle = CreateThread(
                        core::ptr::null_mut(),
                        0,
                        backlot_bootstrap_thread,
                        hinst_dll,
                        0,
                        core::ptr::null_mut(),
                    );
                    if !handle.is_null() {
                        let _ = CloseHandle(handle);
                    }
                }
            }
            1
        }
        DLL_PROCESS_DETACH => {
            // `lpv_reserved.is_null()` means dynamic unload (`FreeLibrary`), whereas non-null
            // means process exit. Because the module was pinned with `GET_MODULE_HANDLE_EX_FLAG_PIN`,
            // dynamic `FreeLibrary` cannot unmap pages beneath `backlot_bootstrap_thread`;
            // signal shutdown cleanly without waiting under the loader lock.
            let dynamic_unload = lpv_reserved.is_null();
            crate::LIFECYCLE.request_detach();
            if dynamic_unload {
                let unreg_raw = SH_UNREGISTER_FN.swap(0, Ordering::AcqRel);
                let hinst_raw = DLL_HINSTANCE.load(Ordering::Acquire);
                if unreg_raw != 0 && hinst_raw != 0 {
                    let unreg = core::mem::transmute::<
                        *const c_void,
                        backlot_native::scripthook_rdr2::FnScriptUnregister,
                    >(unreg_raw as *const c_void);
                    unreg(hinst_raw as *mut c_void);
                }
            }
            1
        }
        _ => 1,
    }
}

fn build_bound_strict_bridge(
    game_root: &std::path::Path,
    exe_name: &str,
) -> backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops> {
    let profile = crate::detect_target_profile(exe_name);
    let paths = backlot_bridge::BacklotPaths::resolve(game_root, None);
    let addr_lib = crate::load_optional_address_lib(&paths.backlot_root);
    let crossmap = crate::load_optional_crossmap(&paths.backlot_root, &profile.game_id);
    let image_base = crate::detect_live_module_base();

    let mut ops = backlot_native::Win32Rage9Ops::auto_connected();
    backlot_native::Rage9NativeOps::configure_runtime_tables(&mut ops, addr_lib, crossmap, image_base);
    let mut bridge = backlot_native::Rage9Bridge::new_strict(ops);
    bridge.bind_current_thread_as_script_fiber();
    bridge
}

fn run_bound_session_loop(
    controller: &crate::AsiLifecycleController,
    game_root: PathBuf,
    exe_name: &str,
    mut frame_yield: impl FnMut(),
) {
    let bridge = build_bound_strict_bridge(&game_root, exe_name);
    let mut session = crate::LiveBootstrapSession::start(
        bridge,
        game_root,
        exe_name,
        backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
        None,
    );
    while !controller.is_shutdown_requested() && !session.is_halted_by_safety_gate() {
        let _ = session.host.bridge.detect_script_vm_reset();
        session.step_once();
        if session.is_halted_by_safety_gate() || controller.is_shutdown_requested() {
            break;
        }
        frame_yield();
    }
    session.shutdown();
    backlot_native::graphics_hook::uninstall_graphics_hooks();
    controller.mark_stopped();
}

struct DirectFiberSessionState {
    session: crate::LiveBootstrapSession<backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops>>,
    fiber_bound: bool,
    last_frame: i32,
}

/// Self-reliant Direct-RAGE bootstrap (zero third-party `ScriptHookRDR2.dll`):
/// extracts canonical RAGE native handlers directly from the live host PE image and installs an
/// `iced-x86` W^X detour on `PLAYER_PED_ID` so Backlot ticks strictly on RDR2's real script fiber.
fn try_run_direct_rage_session(
    controller: &'static crate::AsiLifecycleController,
    game_root: &std::path::Path,
    exe_name: &str,
) -> Result<(), String> {
    let profile = crate::detect_target_profile(exe_name);
    let paths = backlot_bridge::BacklotPaths::resolve(game_root, None);
    let addr_lib = crate::load_optional_address_lib(&paths.backlot_root);
    let crossmap = crate::load_optional_crossmap(&paths.backlot_root, &profile.game_id);
    let image_base = crate::detect_live_module_base();
    if image_base == 0 {
        return Err("live image_base unavailable".into());
    }

    // Give the host game a brief window to finish module decryption/startup before reading `.text`.
    for _ in 0..20 {
        if controller.is_shutdown_requested() {
            return Err("shutdown requested during DirectRage startup wait".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    let mut discovered = None;
    let mut last_err = String::new();
    for attempt in 0..12 {
        if controller.is_shutdown_requested() {
            return Err("shutdown requested during PE native discovery".into());
        }
        match backlot_native::discover_live_direct_natives(image_base) {
            Ok(pair) => {
                discovered = Some(pair);
                break;
            }
            Err(err) => {
                last_err = err;
                if attempt + 1 < 12 {
                    std::thread::sleep(std::time::Duration::from_millis(750));
                }
            }
        }
    }
    let (mut direct_natives, entries) = discovered
        .ok_or_else(|| format!("live PE native discovery failed after retries: {last_err}"))?;
    let native_count = entries.len();

    let player_ped_va = direct_natives
        .resolve_handler_va(crossmap.as_ref(), backlot_native::rdr2_natives::PLAYER_PED_ID)
        .ok_or_else(|| "PLAYER_PED_ID handler not present in extracted native table".to_string())?;
    let frame_count_fn = direct_natives
        .resolve(crossmap.as_ref(), backlot_native::rdr2_natives::GET_FRAME_COUNT);

    let shared_state: Arc<Mutex<Option<DirectFiberSessionState>>> = Arc::new(Mutex::new(None));
    let fiber_halted = Arc::new(AtomicBool::new(false));
    let cb_state = Arc::clone(&shared_state);
    let cb_halted = Arc::clone(&fiber_halted);

    let mut detour = backlot_native::DirectScriptFiberDetour::install(
        player_ped_va,
        Box::new(move |_player_ped| {
            if controller.is_shutdown_requested() || cb_halted.load(Ordering::Acquire) {
                return;
            }
            let Ok(mut guard) = cb_state.try_lock() else {
                return;
            };
            let Some(st) = guard.as_mut() else {
                return;
            };

            // Deduplicate strictly once per host game frame via GET_FRAME_COUNT.
            if let Some(get_frame) = frame_count_fn {
                let mut fctx = backlot_native::ScrNativeCallContext::new();
                fctx.bind_storage_ptrs();
                let fctx_ptr = &mut fctx as *mut backlot_native::ScrNativeCallContext;
                if backlot_native::try_seh(|| unsafe { get_frame(fctx_ptr) }).is_ok() {
                    let frame = fctx.result_i32();
                    if frame == st.last_frame {
                        return;
                    }
                    st.last_frame = frame;
                }
            }

            if !st.fiber_bound {
                st.session.host.bridge.bind_current_thread_as_script_fiber();
                st.fiber_bound = true;
            }
            let _ = st.session.host.bridge.detect_script_vm_reset();
            st.session.step_once();
            if st.session.is_halted_by_safety_gate() {
                cb_halted.store(true, Ordering::Release);
            }
        }),
    )?;

    // Route Backlot's own PLAYER_PED_ID calls directly to the relocated trampoline (zero re-entry).
    let trampoline_va = detour.trampoline_va();
    let _ = unsafe {
        direct_natives.register_raw_addr(
            backlot_native::rdr2_natives::PLAYER_PED_ID,
            trampoline_va as usize,
        )
    };

    let mut ops = backlot_native::Win32Rage9Ops::from_direct_natives(
        direct_natives,
        crossmap,
        addr_lib,
        image_base,
    );

    let mut cr_skeleton_detour: Option<backlot_native::CrSkeletonUpdateDetour> = None;
    let mut cr_skeleton_log_msg = String::from("crSkeleton=unconfigured");
    let mut cr_frame_log_msg = String::from("crFrame=unverified_skip");
    if profile.skeleton_layout.is_verified() {
        match backlot_native::discover_live_cr_skeleton_symbols(image_base) {
            Ok(syms) => {
                let update_va = image_base.wrapping_add(syms.cr_skeleton_update_rva);
                let fast_pose_va = image_base.wrapping_add(syms.cr_frame_fast_pose_rva);
                let handle_to_entity_va = image_base.wrapping_add(syms.handle_to_entity_rva);
                ops.configure_cr_skeleton(
                    handle_to_entity_va,
                    profile.skeleton_layout,
                    profile.bone_map.clone(),
                );
                ops.configure_physics_bone_prefixes(profile.physics_bone_prefixes.clone());
                ops.configure_retarget_profile(profile.retarget_profile.clone());
                if profile.ragdoll_bounds_layout.is_verified() {
                    ops.configure_ragdoll_bounds_layout(profile.ragdoll_bounds_layout);
                }
                let queue_arc = ops.skeleton_queue_arc();

                // Stage 1 pre-expression crFrame detour: only attempted when
                // `target_profile.cr_frame_layout.is_verified()`, preserving Day-1 GTA VI
                // fail-closed safety and falling back cleanly to Stage-2-only if unavailable.
                let cr_frame_cfg = if profile.cr_frame_layout.is_verified() {
                    match backlot_native::discover_live_cr_frame_symbols(image_base) {
                        Ok(f_syms) => {
                            let exprs_va = image_base.wrapping_add(f_syms.exprs_task_rva);
                            let expr_va = image_base.wrapping_add(f_syms.expr_task_rva);
                            cr_frame_log_msg = format!(
                                "crFrame=armed (exprs=0x{exprs_va:x} rva=0x{:x}, expr=0x{expr_va:x} rva=0x{:x}, pose_rva=0x{:x})",
                                f_syms.exprs_task_rva,
                                f_syms.expr_task_rva,
                                f_syms.pose_task_rva
                            );
                            Some((exprs_va, expr_va, profile.cr_frame_layout))
                        }
                        Err(e) => {
                            cr_frame_log_msg = format!(
                                "crFrame=fallback_stage2_only (symbol discovery failed: {e})"
                            );
                            None
                        }
                    }
                } else {
                    cr_frame_log_msg = format!(
                        "crFrame=fallback_stage2_only (cr_frame_layout unverified for target={})",
                        profile.game_id
                    );
                    None
                };

                let install_res = if let Some(cf) = cr_frame_cfg {
                    match backlot_native::CrSkeletonUpdateDetour::install_with_cr_frame(
                        update_va,
                        fast_pose_va,
                        handle_to_entity_va,
                        profile.skeleton_layout,
                        Some(cf),
                        Arc::clone(&queue_arc),
                        true,
                    ) {
                        Ok(det) => Ok(det),
                        Err(cf_err) => {
                            cr_frame_log_msg = format!(
                                "crFrame=fallback_stage2_only (install_with_cr_frame failed: {cf_err})"
                            );
                            backlot_native::CrSkeletonUpdateDetour::install(
                                update_va,
                                fast_pose_va,
                                handle_to_entity_va,
                                profile.skeleton_layout,
                                queue_arc,
                                true,
                            )
                        }
                    }
                } else {
                    backlot_native::CrSkeletonUpdateDetour::install(
                        update_va,
                        fast_pose_va,
                        handle_to_entity_va,
                        profile.skeleton_layout,
                        queue_arc,
                        true,
                    )
                };

                match install_res {
                    Ok(sk_det) => {
                        cr_skeleton_log_msg = format!(
                            "crSkeleton::Update=0x{update_va:x} (rva=0x{:x}), crFrame::FastPoseAndUpdate=0x{fast_pose_va:x} (rva=0x{:x}), handle_to_entity=0x{handle_to_entity_va:x} (rva=0x{:x}), hook=armed, {cr_frame_log_msg}",
                            syms.cr_skeleton_update_rva,
                            syms.cr_frame_fast_pose_rva,
                            syms.handle_to_entity_rva
                        );
                        cr_skeleton_detour = Some(sk_det);
                    }
                    Err(e) => {
                        cr_skeleton_log_msg = format!(
                            "crSkeleton::Update hook install failed (read-only still active): {e} ({cr_frame_log_msg})"
                        );
                    }
                }
            }
            Err(e) => {
                cr_skeleton_log_msg = format!("crSkeleton symbol discovery skipped: {e}");
            }
        }
    }

    let bridge = backlot_native::Rage9Bridge::new_strict(ops);
    let session = crate::LiveBootstrapSession::start(
        bridge,
        game_root.to_path_buf(),
        exe_name,
        backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
        None,
    );

    if let Ok(log) =
        crate::StructuredFileLogger::new(&paths.logs_dir, crate::DEFAULT_MAX_LOG_BYTES)
    {
        let _ = log.log(
            "INFO",
            "fiber",
            &format!(
                "DirectRage self-reliant script-fiber armed (natives={native_count}, target=PLAYER_PED_ID, trampoline=0x{trampoline_va:x}, ScriptHookRDR2=not_required, {cr_skeleton_log_msg})"
            ),
        );
        let cf_level = if cr_frame_log_msg.starts_with("crFrame=armed") {
            "INFO"
        } else {
            "WARN"
        };
        let _ = log.log(cf_level, "cr_frame", &cr_frame_log_msg);
    }

    if let Ok(mut guard) = shared_state.lock() {
        *guard = Some(DirectFiberSessionState {
            session,
            fiber_bound: false,
            last_frame: -1,
        });
    }
    detour.activate();

    while !controller.is_shutdown_requested() && !fiber_halted.load(Ordering::Acquire) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    if let Some(mut sk_det) = cr_skeleton_detour.take() {
        sk_det.uninstall();
    }
    detour.uninstall();
    if let Ok(mut guard) = shared_state.lock() {
        if let Some(mut st) = guard.take() {
            st.session.shutdown();
        }
    }
    backlot_native::graphics_hook::uninstall_graphics_hooks();
    controller.mark_stopped();
    Ok(())
}

unsafe extern "C" fn backlot_script_main() {
    let _ = std::panic::catch_unwind(|| {
        let ctx = FIBER_BOOTSTRAP_CTX
            .get()
            .and_then(|lock| lock.lock().ok().and_then(|mut g| g.take()));
        let Some(ctx) = ctx else {
            return;
        };
        let wait_fn = ctx.wait_fn;
        run_bound_session_loop(
            &crate::LIFECYCLE,
            ctx.game_root,
            &ctx.exe_name,
            move || unsafe { wait_fn(0) },
        );
    });
}

unsafe extern "system" fn backlot_bootstrap_thread(hinst_dll: *mut c_void) -> u32 {
    let _ = std::panic::catch_unwind(|| {
        let controller = &crate::LIFECYCLE;
        let exe_path = std::env::current_exe().ok();
        let game_root = exe_path
            .as_deref()
            .and_then(|p| p.parent())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let exe_name = exe_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("GTA6.exe")
            .to_string();
        let exe_lower = exe_name.to_ascii_lowercase();
        if !matches!(exe_lower.as_str(), "rdr2.exe" | "gta5.exe" | "gta6.exe") {
            return;
        }

        let paths = backlot_bridge::BacklotPaths::resolve(&game_root, None);
        let _ = paths.ensure_dirs();

        if !crate::is_single_player_safe_to_hook() {
            if let Ok(log) = crate::StructuredFileLogger::new(
                &paths.logs_dir,
                crate::DEFAULT_MAX_LOG_BYTES,
            ) {
                let _ = log.log(
                    "WARN",
                    "bootstrap",
                    "single-player gate blocked Backlot.asi bootstrap",
                );
            }
            return;
        }
        if controller.request_attach() != crate::AsiLifecycleState::Starting {
            return;
        }
        if !controller.mark_running() {
            controller.mark_stopped();
            return;
        }

        let _ = crate::diagnostics::win32::install_veh_crash_handler(paths.logs_dir.clone());

        let _ = backlot_native::graphics_hook::try_install_graphics_hooks(
            backlot_native::RenderBackendPreference::Auto,
        );
        if let Some(sh) = backlot_native::ScriptHookRdr2Exports::try_connect_loaded() {
            SH_UNREGISTER_FN.store(sh.script_unregister as usize, Ordering::Release);
            let slot = FIBER_BOOTSTRAP_CTX.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = slot.lock() {
                *guard = Some(FiberBootstrapContext {
                    game_root,
                    exe_name,
                    wait_fn: sh.script_wait,
                });
            }
            let hinst = if !hinst_dll.is_null() {
                hinst_dll
            } else {
                DLL_HINSTANCE.load(Ordering::Acquire) as *mut c_void
            };
            (sh.script_register)(hinst, backlot_script_main);
            return;
        }

        if let Err(err) = try_run_direct_rage_session(controller, &game_root, &exe_name) {
            if let Ok(log) =
                crate::StructuredFileLogger::new(&paths.logs_dir, crate::DEFAULT_MAX_LOG_BYTES)
            {
                let _ = log.log(
                    "WARN",
                    "fiber",
                    &format!(
                        "DirectRage self-reliant attach failed closed ({err}); falling back to StubFallback session"
                    ),
                );
            }
            run_bound_session_loop(
                controller,
                game_root,
                &exe_name,
                || std::thread::sleep(std::time::Duration::from_millis(16)),
            );
        }
    });
    0
}
