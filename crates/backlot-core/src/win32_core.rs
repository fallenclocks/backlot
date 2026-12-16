#![allow(unsafe_code)]

use core::ffi::c_void;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc, Mutex, OnceLock, TryLockError,
    },
    thread::JoinHandle,
    time::Duration,
};

use backlot_bridge::core_abi::preparation::{
    GATE_TRIPPED, NOT_NEEDED, PENDING, PREPARED, RESTORE_FAILED, TIMED_OUT,
};
use backlot_bridge::{
    decode_ipc_line, BacklotCoreHostV1, DetourSlotId, StudioIpcRequest, StudioIpcResponse,
    BACKLOT_CORE_ABI_VERSION, HOST_FLAG_SCRIPTHOOK_FIBER,
};

use crate::skeleton_arming::{
    should_prepare_skeleton_hook, ArmOutcome, CloseOutcome, DeferredHookSlot, Uninstall,
};

impl Uninstall for backlot_native::CrSkeletonUpdateDetour {
    fn uninstall(&mut self) {
        backlot_native::CrSkeletonUpdateDetour::uninstall(self);
    }
}

#[derive(Debug, Clone)]
struct CoreMeta {
    build: backlot_bridge::game_build::ApprovedBuild,
    game_root: PathBuf,

    logs_dir: PathBuf,
    core_generation: u32,
    core_dll_path: Option<String>,
    loaded_unix_ms: u64,
    last_reload_error: Option<String>,
}

/// Serializes `arm_process_hooks` against teardown so an arming step on the monitor thread
/// can never finish after session shutdown (`roadmap.md` Known Gaps).
#[derive(Debug, Default)]
struct ProcessHooksState {
    closed: bool,
    armed: bool,
}

#[derive(Debug, Default)]
struct ProcessHooksGate {
    inner: Mutex<ProcessHooksState>,
}

impl ProcessHooksGate {
    fn arm_once(&self, logs_dir: &Path) -> bool {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if guard.closed || guard.armed {
            return false;
        }
        guard.armed = true;
        arm_process_hooks(logs_dir);
        true
    }

    fn close_and_uninstall(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        guard.closed = true;
        if guard.armed {
            guard.armed = false;
            backlot_native::graphics_hook::uninstall_graphics_hooks();
            crate::diagnostics::win32::uninstall_veh_crash_handler();
        }
    }
}

// An unexpected monitor exit must never leave a permanent confirmation.
struct GateMonitor;

impl GateMonitor {
    fn run(stop_arm: &AtomicBool, logs_dir: &Path, arm: impl FnMut()) {
        Self::monitor(
            stop_arm,
            backlot_native::shim_host::shim_is_shutdown_requested,
            arm,
            || Self::warn_expired(logs_dir),
            || std::thread::sleep(Duration::from_millis(50)),
        );
    }

    fn monitor(
        stop_arm: &AtomicBool,
        preparing: impl Fn() -> bool,
        mut arm: impl FnMut(),
        mut expired: impl FnMut(),
        mut wait: impl FnMut(),
    ) {
        let _monitor = GateMonitor;
        let gate = backlot_native::global_safety_gate();
        while !stop_arm.load(Ordering::Acquire) {
            if backlot_native::safety_gate::monitor_heartbeat() {
                expired();
            }
            if gate.is_tripped() {
                backlot_native::shim_host::shim_trip_process_gate();
                return;
            }
            // Prepare-unload can be cancelled without core shutdown. It
            // suppresses installation but must never stop the heartbeat.
            if !preparing() && !stop_arm.load(Ordering::Acquire) && gate.is_confirmed() {
                arm();
            }
            wait();
        }
    }

    fn warn_expired(logs_dir: &Path) {
        if let Ok(log) = crate::StructuredFileLogger::new(logs_dir, crate::DEFAULT_MAX_LOG_BYTES) {
            let _ = log.log(
                "WARN",
                "gate",
                "Single-player confirmation expired after missed probes. Hooks paused pending fresh confirmation.",
            );
        }
    }
}

fn fail_closed_without_monitor() {
    backlot_native::global_safety_gate().trip();
    backlot_native::shim_host::shim_trip_process_gate();
}

impl Drop for GateMonitor {
    fn drop(&mut self) {
        if std::thread::panicking() {
            fail_closed_without_monitor();
        }
    }
}

#[test]
fn monitor_survives_cancelled_prepare_until_real_shutdown() {
    // The real hook guard reads a process-wide gate. Run the exercise in
    // its own test process so parallel tests never inherit confirmation.
    const CHILD: &str = "BACKLOT_MONITOR_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "win32_core::monitor_survives_cancelled_prepare_until_real_shutdown"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    use std::cell::Cell;
    let gate = backlot_native::global_safety_gate();
    for _ in 0..backlot_bridge::SafetyGate::LIVE_CONFIRM_PROBES {
        gate.observe(backlot_bridge::SessionProbe::SinglePlayer, false);
    }
    let stop_arm = AtomicBool::new(false);
    let beat = Cell::new(0);
    let mut install_beats = Vec::new();
    let mut expiries = Vec::new();
    GateMonitor::monitor(
        &stop_arm,
        // The transient request clears after beat 5. A second attempt times
        // out draining and leaves the shim parked from beat 8 until shutdown.
        || (1..5).contains(&beat.get()) || beat.get() >= 7,
        || install_beats.push(beat.get() + 1),
        || expiries.push(beat.get() + 1),
        || {
            beat.set(beat.get() + 1);
            assert!(beat.get() <= 21, "monitor ignored stop_arm");
            assert_eq!(backlot_native::hooks_permitted(), beat.get() < 20);
            if beat.get() == 21 {
                stop_arm.store(true, Ordering::Release);
            }
        },
    );
    assert_eq!(beat.get(), 21);
    assert_eq!(expiries, [20]);
    assert_eq!(install_beats, [1, 6, 7]);
    assert_eq!(backlot_native::hook_entry_guard(|| "hook").unwrap_or("original"), "original");
}

struct DirectFiberSessionState {
    session: crate::LiveBootstrapSession<backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops>>,
    fiber_bound: bool,
    last_frame: i32,
}

struct ScriptHookState {
    session: Option<
        crate::LiveBootstrapSession<backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops>>,
    >,
    restored: bool,
    shut_down: bool,
}

enum CoreSessionKind {
    DirectRage {
        shared_state: Arc<Mutex<Option<DirectFiberSessionState>>>,
        detour: Option<backlot_native::DirectScriptFiberDetour>,
        fiber_halted: Arc<AtomicBool>,
        fiber_status: Arc<AtomicU8>,
        unload_requested: Arc<AtomicBool>,
        stop_arm: Arc<AtomicBool>,
        arm_thread: Option<JoinHandle<()>>,
        hooks_gate: Arc<ProcessHooksGate>,
        cr_skeleton_detour: Arc<Mutex<Option<backlot_native::CrSkeletonUpdateDetour>>>,
    },
    ScriptHookFiber {
        meta: CoreMeta,
        state: Arc<Mutex<ScriptHookState>>,
        slot: Arc<DeferredHookSlot<DeferredSkeletonArming, backlot_native::CrSkeletonUpdateDetour>>,
        closed: OnceLock<CloseOutcome>,
        hooks_gate: Arc<ProcessHooksGate>,
        stop_arm: Arc<AtomicBool>,
        arm_thread: Option<JoinHandle<()>>,
    },
    StubFallback {
        stop: Arc<AtomicBool>,
        worker: Option<JoinHandle<()>>,
        logs_dir: PathBuf,
    },
}

struct CoreInstance {
    kind: CoreSessionKind,
    preparation: AtomicU8,
}

fn direct_restore_attempt(bound: bool, attempts: &mut u8, restore: impl FnOnce() -> bool) -> u8 {
    if !bound {
        return NOT_NEEDED;
    }
    *attempts += 1;
    if restore() {
        PREPARED
    } else if *attempts >= 3 {
        RESTORE_FAILED
    } else {
        PENDING
    }
}

unsafe fn utf8_from_raw(ptr: *const u8, len: usize) -> Option<String> {
    if ptr.is_null() || len == 0 {
        return None;
    }
    let slice = core::slice::from_raw_parts(ptr, len);
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn wire_session_core_metadata(
    session: &mut crate::LiveBootstrapSession<
        backlot_native::Rage9Bridge<backlot_native::Win32Rage9Ops>,
    >,
    meta: &CoreMeta,
) {
    session.set_core_metadata(
        meta.core_generation,
        meta.core_dll_path.clone(),
        meta.loaded_unix_ms,
        meta.last_reload_error.clone(),
    );
    session.set_core_reload_handler(Arc::new(|source_path| {
        backlot_native::shim_host::shim_request_reload(source_path.as_deref())?;
        Ok("queued BacklotCore.dll reload".to_string())
    }));
}

fn arm_process_hooks(logs_dir: &Path) {
    let _ = crate::diagnostics::win32::install_veh_crash_handler(logs_dir.to_path_buf());
    let summary = backlot_native::graphics_hook::try_install_graphics_hooks(
        backlot_native::RenderBackendPreference::Auto,
    );
    if let Ok(log) = crate::StructuredFileLogger::new(logs_dir, crate::DEFAULT_MAX_LOG_BYTES) {
        let _ = log.log(
            "INFO",
            "gate",
            &format!(
                "single-player confirmed; armed crash handler and graphics hooks (dx12={}, vulkan={})",
                summary.is_dx12_installed(),
                summary.is_vulkan_installed()
            ),
        );
    }
}

struct SkeletonDiscovery {
    deferred: Option<DeferredSkeletonArming>,
    cr_skeleton_log: String,
    cr_frame_log: String,
}

fn discover_and_configure_skeleton(
    image_base: u64,
    profile: &backlot_native::GameTargetProfile,
    ops: &mut backlot_native::Win32Rage9Ops,
) -> SkeletonDiscovery {
    let mut deferred_skeleton: Option<DeferredSkeletonArming> = None;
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
                ops.configure_explicitly_driven_physics_bones(
                    profile.explicitly_driven_physics_bones.clone(),
                );
                ops.configure_ped_ik_reset_flags(profile.ped_ik_reset_flags);
                ops.configure_retarget_profile(profile.retarget_profile.clone());
                if profile.ragdoll_bounds_layout.is_verified() {
                    ops.configure_ragdoll_bounds_layout(profile.ragdoll_bounds_layout);
                }
                let queue_arc = ops.skeleton_queue_arc();

                let cr_frame_cfg = if profile.cr_frame_layout.is_verified() {
                    match backlot_native::discover_live_cr_frame_symbols(image_base) {
                        Ok(f_syms) => {
                            let exprs_va = image_base.wrapping_add(f_syms.exprs_task_rva);
                            let expr_va = image_base.wrapping_add(f_syms.expr_task_rva);
                            cr_frame_log_msg = format!(
                                "crFrame=resolved (exprs=0x{exprs_va:x} rva=0x{:x}, expr=0x{expr_va:x} rva=0x{:x}, pose_rva=0x{:x})",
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

                cr_skeleton_log_msg = format!(
                    "crSkeleton::Update=0x{update_va:x} (rva=0x{:x}), crFrame::FastPoseAndUpdate=0x{fast_pose_va:x} (rva=0x{:x}), handle_to_entity=0x{handle_to_entity_va:x} (rva=0x{:x}), hook=deferred_until_gate_confirms",
                    syms.cr_skeleton_update_rva,
                    syms.cr_frame_fast_pose_rva,
                    syms.handle_to_entity_rva
                );
                deferred_skeleton = Some(DeferredSkeletonArming {
                    update_va,
                    fast_pose_va,
                    handle_to_entity_va,
                    layout: profile.skeleton_layout,
                    cr_frame: cr_frame_cfg,
                    cr_frame_note: cr_frame_log_msg.clone(),
                    queue: queue_arc,
                });
            }
            Err(e) => {
                cr_skeleton_log_msg = format!("crSkeleton symbol discovery skipped: {e}");
            }
        }
    }
    SkeletonDiscovery {
        deferred: deferred_skeleton,
        cr_skeleton_log: cr_skeleton_log_msg,
        cr_frame_log: cr_frame_log_msg,
    }
}

struct DeferredSkeletonArming {
    update_va: u64,
    fast_pose_va: u64,
    handle_to_entity_va: u64,
    layout: backlot_native::SkeletonLayoutSpec,
    cr_frame: Option<(u64, u64, backlot_native::CrFrameLayoutSpec)>,
    cr_frame_note: String,
    queue: Arc<backlot_native::CrSkeletonWriteQueue>,
}

impl DeferredSkeletonArming {
    fn install(self) -> (Option<backlot_native::CrSkeletonUpdateDetour>, String) {
        let Self {
            update_va,
            fast_pose_va,
            handle_to_entity_va,
            layout,
            cr_frame,
            mut cr_frame_note,
            queue,
        } = self;
        let install_res = if let Some(cf) = cr_frame {
            match backlot_native::CrSkeletonUpdateDetour::install_with_cr_frame(
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                layout,
                Some(cf),
                Arc::clone(&queue),
                true,
            ) {
                Ok(det) => Ok(det),
                Err(cf_err) => {
                    cr_frame_note = format!(
                        "crFrame=fallback_stage2_only (install_with_cr_frame failed: {cf_err})"
                    );
                    backlot_native::CrSkeletonUpdateDetour::install(
                        update_va,
                        fast_pose_va,
                        handle_to_entity_va,
                        layout,
                        queue,
                        true,
                    )
                }
            }
        } else {
            backlot_native::CrSkeletonUpdateDetour::install(
                update_va,
                fast_pose_va,
                handle_to_entity_va,
                layout,
                queue,
                true,
            )
        };
        match install_res {
            Ok(det) => (
                Some(det),
                format!(
                    "crSkeleton::Update=0x{update_va:x}, crFrame::FastPoseAndUpdate=0x{fast_pose_va:x}, handle_to_entity=0x{handle_to_entity_va:x}, hook=armed, {cr_frame_note}"
                ),
            ),
            Err(e) => (
                None,
                format!(
                    "crSkeleton::Update hook install failed (read-only still active): {e} ({cr_frame_note})"
                ),
            ),
        }
    }
}

fn park_scripthook_skeleton_plan(
    slot: &DeferredHookSlot<DeferredSkeletonArming, backlot_native::CrSkeletonUpdateDetour>,
    ops: &mut backlot_native::Win32Rage9Ops,
    image_base: u64,
    profile: &backlot_native::GameTargetProfile,
    logs_dir: &Path,
) {
    if !should_prepare_skeleton_hook(true, ops.mode()) {
        let _ = slot.park(None);
        return;
    }
    let SkeletonDiscovery {
        deferred,
        cr_skeleton_log,
        cr_frame_log,
    } = discover_and_configure_skeleton(image_base, profile, ops);
    let resolved = deferred.is_some();
    let parked = slot.park(deferred);
    let Ok(log) = crate::StructuredFileLogger::new(logs_dir, crate::DEFAULT_MAX_LOG_BYTES) else {
        return;
    };
    if !resolved {
        let _ = log.log(
            "WARN",
            "cr_skeleton",
            &format!(
                "ScriptHookRDR2 mode: skeleton hook will not be installed, custom animation stays off ({cr_skeleton_log})"
            ),
        );
        return;
    }
    if parked {
        let _ = log.log(
            "INFO",
            "cr_skeleton",
            &format!("ScriptHookRDR2 mode: skeleton symbols resolved ({cr_skeleton_log})"),
        );
    } else {
        let _ = log.log(
            "WARN",
            "cr_skeleton",
            "ScriptHookRDR2 mode: skeleton hook slot already used; custom animation stays off",
        );
    }
    let cf_level = if cr_frame_log.starts_with("crFrame=resolved") {
        "INFO"
    } else {
        "WARN"
    };
    let _ = log.log(cf_level, "cr_frame", &cr_frame_log);
}

fn arm_scripthook_skeleton_hook(
    slot: &DeferredHookSlot<DeferredSkeletonArming, backlot_native::CrSkeletonUpdateDetour>,
    logs_dir: &Path,
) -> bool {
    let gate = backlot_native::global_safety_gate();
    let mut install_msg = String::new();
    let outcome = slot.arm_if_confirmed(
        || gate.state(),
        |plan| {
            let (detour, msg) = plan.install();
            install_msg = msg;
            detour
        },
    );
    let (level, text) = match outcome {
        ArmOutcome::NotReady => return false,
        ArmOutcome::NothingToArm => return true,
        ArmOutcome::Armed => (
            "INFO",
            format!(
                "ScriptHookRDR2 mode: single-player confirmed; skeleton hook armed ({install_msg})"
            ),
        ),
        ArmOutcome::InstallFailed => (
            "WARN",
            format!(
                "ScriptHookRDR2 mode: skeleton hook could not be armed, custom animation stays off ({install_msg})"
            ),
        ),
        ArmOutcome::RevokedOnTrip => (
            "WARN",
            "ScriptHookRDR2 mode: safety gate tripped while the skeleton hook was being installed; it was removed again".to_string(),
        ),
        ArmOutcome::AbandonedOnTrip => (
            "WARN",
            "ScriptHookRDR2 mode: safety gate tripped before the skeleton hook was installed; nothing was installed".to_string(),
        ),
    };
    if let Ok(log) = crate::StructuredFileLogger::new(logs_dir, crate::DEFAULT_MAX_LOG_BYTES) {
        let _ = log.log(level, "cr_skeleton", &text);
    }
    true
}

fn try_start_direct_rage(meta: &CoreMeta) -> Result<CoreSessionKind, String> {
    let profile = backlot_native::GameTargetProfile::rdr2_testbed();
    let paths = backlot_bridge::BacklotPaths::resolve(&meta.game_root, None);
    let (addr_lib, crossmap) = crate::load_runtime_tables(&meta.build);
    let image_base = crate::detect_live_module_base();
    if image_base == 0 {
        return Err("live image_base unavailable".into());
    }

    // Only wait for module decryption on Gen 1 cold boot; Gen 2+ reloads attach immediately.
    if meta.core_generation <= 1 {
        for _ in 0..20 {
            if backlot_native::shim_host::shim_is_shutdown_requested() {
                return Err("shutdown requested during DirectRage startup wait".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    let mut discovered = None;
    let mut last_err = String::new();
    let max_attempts = if meta.core_generation <= 1 { 12 } else { 3 };
    for attempt in 0..max_attempts {
        if backlot_native::shim_host::shim_is_shutdown_requested() {
            return Err("shutdown requested during PE native discovery".into());
        }
        match backlot_native::discover_live_direct_natives(image_base) {
            Ok(pair) => {
                discovered = Some(pair);
                break;
            }
            Err(err) => {
                last_err = err;
                if attempt + 1 < max_attempts {
                    std::thread::sleep(Duration::from_millis(750));
                }
            }
        }
    }
    let (mut direct_natives, entries) = discovered
        .ok_or_else(|| format!("live PE native discovery failed after retries: {last_err}"))?;
    let native_count = entries.len();

    let cached_fiber_va =
        backlot_native::shim_host::shim_get_detour_target(DetourSlotId::DirectFiber);
    let player_ped_va = if cached_fiber_va != 0 {
        cached_fiber_va
    } else {
        direct_natives
            .resolve_handler_va(crossmap.as_ref(), backlot_native::rdr2_natives::PLAYER_PED_ID)
            .ok_or_else(|| {
                "PLAYER_PED_ID handler not present in extracted native table".to_string()
            })?
    };
    let frame_count_fn = direct_natives
        .resolve(crossmap.as_ref(), backlot_native::rdr2_natives::GET_FRAME_COUNT);

    let shared_state: Arc<Mutex<Option<DirectFiberSessionState>>> = Arc::new(Mutex::new(None));
    let fiber_halted = Arc::new(AtomicBool::new(false));
    let fiber_status = Arc::new(AtomicU8::new(PENDING));
    let unload_requested = Arc::new(AtomicBool::new(false));

    let cb_state = Arc::clone(&shared_state);
    let cb_halted = Arc::clone(&fiber_halted);
    let cb_status = Arc::clone(&fiber_status);
    let cb_unload = Arc::clone(&unload_requested);
    let mut restore_attempts = 0u8;

    let detour = backlot_native::DirectScriptFiberDetour::install(
        player_ped_va,
        Box::new(move |_player_ped| {
            let gate = backlot_native::global_safety_gate();
            if gate.is_tripped() {
                backlot_native::shim_host::shim_trip_process_gate();
                if cb_unload.load(Ordering::Acquire)
                    || backlot_native::shim_host::shim_is_shutdown_requested()
                    || crate::LIFECYCLE.is_shutdown_requested()
                {
                    cb_status.store(GATE_TRIPPED, Ordering::Release);
                }
                return;
            }
            if cb_halted.load(Ordering::Acquire) || cb_status.load(Ordering::Acquire) != PENDING {
                return;
            }
            let mut guard = match cb_state.try_lock() {
                Ok(guard) => guard,
                Err(std::sync::TryLockError::WouldBlock) => return,
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    backlot_native::global_safety_gate().trip();
                    backlot_native::shim_host::shim_trip_process_gate();
                    cb_halted.store(true, Ordering::Release);
                    return;
                }
            };
            let Some(st) = guard.as_mut() else {
                return;
            };
            if cb_unload.load(Ordering::Acquire)
                || backlot_native::shim_host::shim_is_shutdown_requested()
                || crate::LIFECYCLE.is_shutdown_requested()
            {
                sync_shutdown_gate();
                let gate = backlot_native::global_safety_gate();
                let status = if gate.is_tripped() {
                    GATE_TRIPPED
                } else if !gate.is_confirmed() {
                    NOT_NEEDED
                } else {
                    direct_restore_attempt(st.fiber_bound, &mut restore_attempts, || {
                        st.session.restore_game_state()
                    })
                };
                cb_status.store(status, Ordering::Release);
                return;
            }

            if gate.is_tripped() {
                return;
            }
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

            if gate.is_tripped() {
                return;
            }
            if !st.fiber_bound {
                st.session.host.bridge.bind_current_thread_as_script_fiber();
                st.fiber_bound = true;
            }
            let _ = st.session.host.bridge.detect_script_vm_reset();
            st.session.step_once();
            if st.session.is_halted_by_safety_gate()
                || backlot_native::global_safety_gate().is_tripped()
            {
                backlot_native::shim_host::shim_trip_process_gate();
                cb_halted.store(true, Ordering::Release);
            }
        }),
    )?;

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
    ops.bind_safety_gate(backlot_native::global_safety_gate());

    let SkeletonDiscovery {
        deferred: mut deferred_skeleton,
        cr_skeleton_log: cr_skeleton_log_msg,
        cr_frame_log: cr_frame_log_msg,
    } = discover_and_configure_skeleton(image_base, &profile, &mut ops);

    let bridge = backlot_native::Rage9Bridge::new_strict(ops);
    let mut session = crate::LiveBootstrapSession::start_approved(
        bridge,
        &meta.build,
        backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
        None,
    );
    session.bind_process_safety_gate(backlot_native::global_safety_gate());
    wire_session_core_metadata(&mut session, meta);

    if let Ok(log) =
        crate::StructuredFileLogger::new(&paths.logs_dir, crate::DEFAULT_MAX_LOG_BYTES)
    {
        let _ = log.log(
            "INFO",
            "fiber",
            &format!(
                "BacklotCore gen={} DirectRage foothold active (natives={native_count}, target=PLAYER_PED_ID, trampoline=0x{trampoline_va:x}, {cr_skeleton_log_msg})",
                meta.core_generation
            ),
        );
        let cf_level = if cr_frame_log_msg.starts_with("crFrame=resolved") {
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

    let stop_arm = Arc::new(AtomicBool::new(false));
    let hooks_gate = Arc::new(ProcessHooksGate::default());
    let cr_skeleton_detour: Arc<Mutex<Option<backlot_native::CrSkeletonUpdateDetour>>> =
        Arc::new(Mutex::new(None));

    let arm_stop = Arc::clone(&stop_arm);
    let arm_halted = Arc::clone(&fiber_halted);
    let arm_hooks_gate = Arc::clone(&hooks_gate);
    let arm_sk = Arc::clone(&cr_skeleton_detour);
    let arm_logs_dir = paths.logs_dir.clone();
    let arm_thread = std::thread::Builder::new()
        .name("backlot-core-arm".into())
        .spawn(move || {
            let mut armed = false;
            GateMonitor::run(&arm_stop, &arm_logs_dir, || {
                if !armed && !arm_halted.load(Ordering::Acquire) {
                    armed = true;
                    if arm_hooks_gate.arm_once(&arm_logs_dir) {
                        if let Some(plan) = deferred_skeleton.take() {
                            let (det, msg) = plan.install();
                            let installed = det.is_some();
                            if let Ok(mut sk_guard) = arm_sk.lock() {
                                if !arm_stop.load(Ordering::Acquire) {
                                    *sk_guard = det;
                                } else if let Some(mut d) = det {
                                    d.uninstall();
                                }
                            }
                            if let Ok(log) = crate::StructuredFileLogger::new(
                                &arm_logs_dir,
                                crate::DEFAULT_MAX_LOG_BYTES,
                            ) {
                                let level = if installed { "INFO" } else { "WARN" };
                                let _ = log.log(level, "cr_skeleton", &msg);
                            }
                        }
                    }
                }
            });
        })
        .map_err(|_| fail_closed_without_monitor())
        .ok();
    if arm_thread.is_some() {
        detour.activate();
    }

    Ok(CoreSessionKind::DirectRage {
        shared_state,
        detour: Some(detour),
        fiber_halted,
        fiber_status,
        unload_requested,
        stop_arm,
        arm_thread,
        hooks_gate,
        cr_skeleton_detour,
    })
}

fn sync_shutdown_gate() {
    if backlot_native::shim_host::shim_is_process_gate_tripped() {
        backlot_native::global_safety_gate().trip();
    }
}

fn start_stub_fallback(meta: &CoreMeta) -> CoreSessionKind {
    // Pin explicitly to StubFallback so a late-loading ScriptHookRDR2.dll never triggers a
    // mid-session backend mode switch (`roadmap.md` Known Gaps).
    let mut ops = backlot_native::Win32Rage9Ops::stub_fallback();
    ops.bind_safety_gate(backlot_native::global_safety_gate());
    let mut bridge = backlot_native::Rage9Bridge::new_strict(ops);
    bridge.bind_current_thread_as_script_fiber();
    let mut session = crate::LiveBootstrapSession::start_approved(
        bridge,
        &meta.build,
        backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
        None,
    );
    session.bind_process_safety_gate(backlot_native::global_safety_gate());
    wire_session_core_metadata(&mut session, meta);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_worker = Arc::clone(&stop);
    let worker = std::thread::Builder::new()
        .name("backlot-core-stub".into())
        .spawn(move || {
            // Only this worker drives the pinned, non-native stub bridge.
            session.host.bridge.bind_current_thread_as_script_fiber();
            while !stop_worker.load(Ordering::Acquire)
                && !session.is_halted_by_safety_gate()
                && !backlot_native::global_safety_gate().is_tripped()
                && !backlot_native::shim_host::shim_is_shutdown_requested()
                && !crate::LIFECYCLE.is_shutdown_requested()
            {
                let _ = session.host.bridge.detect_script_vm_reset();
                session.step_once();
                if session.is_halted_by_safety_gate()
                    || backlot_native::global_safety_gate().is_tripped()
                {
                    backlot_native::shim_host::shim_trip_process_gate();
                    break;
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            sync_shutdown_gate();
            session.shutdown_stub();
        })
        .ok();

    CoreSessionKind::StubFallback {
        stop,
        worker,
        logs_dir: meta.logs_dir.clone(),
    }
}

fn start_scripthook_core(meta: CoreMeta) -> CoreSessionKind {
    let slot = Arc::new(DeferredHookSlot::new());
    let hooks_gate = Arc::new(ProcessHooksGate::default());
    let stop_arm = Arc::new(AtomicBool::new(false));

    let arm_slot = Arc::clone(&slot);
    let arm_hooks_gate = Arc::clone(&hooks_gate);
    let arm_stop = Arc::clone(&stop_arm);
    let arm_logs = meta.logs_dir.clone();
    let arm_thread = std::thread::Builder::new()
        .name("backlot-core-sh-arm".into())
        .spawn(move || {
            let mut process_armed = false;
            let mut skeleton_armed = false;
            GateMonitor::run(&arm_stop, &arm_logs, || {
                if !process_armed {
                    process_armed = true;
                    let _ = arm_hooks_gate.arm_once(&arm_logs);
                }
                if !skeleton_armed {
                    skeleton_armed = arm_scripthook_skeleton_hook(&arm_slot, &arm_logs);
                }
            });
        })
        .map_err(|_| fail_closed_without_monitor())
        .ok();

    CoreSessionKind::ScriptHookFiber {
        meta,
        state: Arc::new(Mutex::new(ScriptHookState {
            session: None,
            restored: false,
            shut_down: false,
        })),
        slot,
        closed: OnceLock::new(),
        hooks_gate,
        stop_arm,
        arm_thread,
    }
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_abi_version() -> u32 {
    std::panic::catch_unwind(|| BACKLOT_CORE_ABI_VERSION).unwrap_or(0)
}

fn approved_core_host(
    current: Option<&Path>,
    root: &Path,
    name: &str,
) -> Result<backlot_bridge::game_build::ApprovedBuild, &'static str> {
    use backlot_bridge::game_build;
    let path = current.ok_or(game_build::REFUSAL)?;
    if path.parent() != Some(root) || !name.eq_ignore_ascii_case(game_build::IMAGE) {
        return Err(game_build::REFUSAL);
    }
    game_build::check(game_build::PROFILE, path)
}

#[cfg(test)]
#[path = "../../game_build_fixture.rs"]
mod game_build_fixture;

#[test]
fn core_refuses_unknown_image_before_attach_or_stub_fallback() {
    let root = std::env::temp_dir().join(format!("backlot_core_unknown_{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let exe = root.join("RDR2.exe");
    std::fs::write(&exe, game_build_fixture::image()).unwrap();
    assert!(approved_core_host(Some(&exe), &root, "RDR2.exe").is_err());
    assert!(approved_core_host(None, &root, "RDR2.exe").is_err());
    std::fs::remove_dir_all(root).unwrap();
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_init(host: *const BacklotCoreHostV1) -> *mut c_void {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if host.is_null() {
            return core::ptr::null_mut();
        }
        if backlot_native::shim_host::register_shim_host(host).is_err() {
            return core::ptr::null_mut();
        }
        let h = &*host;
        if backlot_native::shim_host::shim_is_process_gate_tripped() {
            backlot_native::shim_host::clear_shim_host();
            return core::ptr::null_mut();
        }
        if !crate::is_single_player_safe_to_hook() {
            backlot_native::shim_host::shim_trip_process_gate();
            backlot_native::shim_host::clear_shim_host();
            return core::ptr::null_mut();
        }

        let game_root = utf8_from_raw(h.game_root_utf8, h.game_root_len)
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let exe_name = utf8_from_raw(h.exe_name_utf8, h.exe_name_len).unwrap_or_default();
        let Ok(build) = approved_core_host(
            std::env::current_exe().ok().as_deref(),
            &game_root,
            &exe_name,
        ) else {
            let paths = backlot_bridge::BacklotPaths::resolve(&game_root, None);
            if let Ok(log) = crate::StructuredFileLogger::new(&paths.logs_dir, crate::DEFAULT_MAX_LOG_BYTES) {
                let _ = log.log("ERROR", "bootstrap", backlot_bridge::game_build::REFUSAL);
            }
            backlot_native::shim_host::shim_trip_process_gate();
            backlot_native::shim_host::clear_shim_host();
            return core::ptr::null_mut();
        };
        let core_dll_path = utf8_from_raw(h.core_dll_path_utf8, h.core_dll_path_len);
        let last_reload_error = utf8_from_raw(h.last_reload_error_utf8, h.last_reload_error_len);
        let paths = backlot_bridge::BacklotPaths::resolve(&game_root, None);
        let _ = paths.ensure_dirs();

        let meta = CoreMeta {
            build,
            game_root,

            logs_dir: paths.logs_dir.clone(),
            core_generation: h.core_generation.max(1),
            core_dll_path,
            loaded_unix_ms: h.loaded_unix_ms,
            last_reload_error,
        };

        crate::LIFECYCLE.reset_shutdown_flag();
        if crate::LIFECYCLE.request_attach() == crate::AsiLifecycleState::Starting {
            let _ = crate::LIFECYCLE.mark_running();
        }

        let kind = if (h.flags & HOST_FLAG_SCRIPTHOOK_FIBER) != 0 {
            start_scripthook_core(meta)
        } else {
            match try_start_direct_rage(&meta) {
                Ok(kind) => kind,
                Err(err) => {
                    if let Ok(log) = crate::StructuredFileLogger::new(
                        &meta.logs_dir,
                        crate::DEFAULT_MAX_LOG_BYTES,
                    ) {
                        let _ = log.log(
                            "WARN",
                            "fiber",
                            &format!(
                                "DirectRage attach failed closed ({err}); falling back to StubFallback session"
                            ),
                        );
                    }
                    start_stub_fallback(&meta)
                }
            }
        };

        Box::into_raw(Box::new(CoreInstance {
            kind,
            preparation: AtomicU8::new(PENDING),
        }))
        .cast::<c_void>()
    }))
    .unwrap_or(core::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_on_fiber_tick(instance: *mut c_void, _player_ped: u32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if instance.is_null() {
            return;
        }
        let core = &*(instance as *const CoreInstance);
        let CoreSessionKind::ScriptHookFiber {
            meta, state, slot, ..
        } = &core.kind
        else {
            return;
        };
        let gate = backlot_native::global_safety_gate();
        if gate.is_tripped() {
            backlot_native::shim_host::shim_trip_process_gate();
            return;
        }
        let mut st = match state.try_lock() {
            Ok(st) => st,
            Err(std::sync::TryLockError::WouldBlock) => return,
            Err(std::sync::TryLockError::Poisoned(_)) => {
                gate.trip();
                backlot_native::shim_host::shim_trip_process_gate();
                return;
            }
        };
        if st.shut_down || st.restored {
            return;
        }
        if st.session.is_none() {
            let profile = backlot_native::GameTargetProfile::rdr2_testbed();
            let paths = backlot_bridge::BacklotPaths::resolve(&meta.game_root, None);
            let (addr_lib, crossmap) = crate::load_runtime_tables(&meta.build);
            let image_base = crate::detect_live_module_base();

            let mut ops = backlot_native::Win32Rage9Ops::auto_connected();
            ops.bind_safety_gate(backlot_native::global_safety_gate());
            backlot_native::Rage9NativeOps::configure_runtime_tables(
                &mut ops,
                addr_lib,
                crossmap,
                image_base,
            );
            park_scripthook_skeleton_plan(slot, &mut ops, image_base, &profile, &paths.logs_dir);
            let mut bridge = backlot_native::Rage9Bridge::new_strict(ops);
            bridge.bind_current_thread_as_script_fiber();

            let mut session = crate::LiveBootstrapSession::start_approved(
                bridge,
                &meta.build,
                backlot_bridge::DEFAULT_STUDIO_IPC_PORT,
                None,
            );
            session.bind_process_safety_gate(backlot_native::global_safety_gate());
            wire_session_core_metadata(&mut session, meta);
            st.session = Some(session);
        }

        if let Some(session) = st.session.as_mut() {
            if session.is_halted_by_safety_gate() || gate.is_tripped() {
                backlot_native::shim_host::shim_trip_process_gate();
                return;
            }
            let _ = session.host.bridge.detect_script_vm_reset();
            session.step_once();
            if session.is_halted_by_safety_gate()
                || backlot_native::global_safety_gate().is_tripped()
            {
                backlot_native::shim_host::shim_trip_process_gate();
            }
        }
    }));
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_prepare_unload_on_fiber(instance: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if instance.is_null() {
            return;
        }
        sync_shutdown_gate();
        let core = &*(instance as *const CoreInstance);
        let status = match &core.kind {
            CoreSessionKind::DirectRage {
                unload_requested,
                fiber_status,
                fiber_halted,
                shared_state,
                ..
            } => {
                unload_requested.store(true, Ordering::Release);
                let never_bound = shared_state
                    .try_lock()
                    .is_ok_and(|s| s.as_ref().is_none_or(|st| !st.fiber_bound));
                if never_bound || !backlot_native::global_safety_gate().is_confirmed() {
                    NOT_NEEDED
                } else if fiber_halted.load(Ordering::Acquire) || shared_state.is_poisoned() {
                    RESTORE_FAILED
                } else {
                    for _ in 0..75 {
                        if fiber_status.load(Ordering::Acquire) != PENDING
                            || backlot_native::global_safety_gate().is_tripped()
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    match fiber_status.load(Ordering::Acquire) {
                        PENDING => TIMED_OUT,
                        status => status,
                    }
                }
            }
            CoreSessionKind::ScriptHookFiber {
                state, stop_arm, ..
            } => {
                stop_arm.store(true, Ordering::Release);
                match state.try_lock() {
                    Err(TryLockError::Poisoned(_) | TryLockError::WouldBlock) => RESTORE_FAILED,
                    Ok(st)
                        if st.session.is_none()
                            || !backlot_native::global_safety_gate().is_confirmed() =>
                    {
                        NOT_NEEDED
                    }
                    Ok(mut st) => {
                        if !st.restored {
                            st.restored =
                                st.session.as_mut().is_some_and(|s| s.restore_game_state());
                        }
                        if st.restored {
                            PREPARED
                        } else {
                            RESTORE_FAILED
                        }
                    }
                }
            }
            CoreSessionKind::StubFallback { .. } => PREPARED,
        };
        sync_shutdown_gate();
        let status = if backlot_native::global_safety_gate().is_tripped() {
            GATE_TRIPPED
        } else {
            status
        };
        core.preparation.store(status, Ordering::Release);
    }));
}

/// The supervisor stops arming and closes the skeleton slot before trampoline drain.
/// Closure can wait for an install, so it must never run on the script fiber.
#[no_mangle]
pub unsafe extern "C" fn backlot_core_preparation_status(instance: *mut c_void) -> u8 {
    std::panic::catch_unwind(|| {
        let Some(core) = (instance as *const CoreInstance).as_ref() else {
            return PENDING;
        };
        if let CoreSessionKind::ScriptHookFiber {
            stop_arm,
            closed,
            slot,
            ..
        } = &core.kind
        {
            stop_arm.store(true, Ordering::Release);
            closed.get_or_init(|| slot.close());
        }
        core.preparation.load(Ordering::Acquire)
    })
    .unwrap_or(PENDING)
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_shutdown(instance: *mut c_void) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::LIFECYCLE.request_detach();
        sync_shutdown_gate();
        if !instance.is_null() {
            let mut boxed = Box::from_raw(instance as *mut CoreInstance);
            let status = boxed.preparation.load(Ordering::Acquire);
            match &mut boxed.kind {
                CoreSessionKind::DirectRage {
                    shared_state,
                    detour,
                    unload_requested,
                    stop_arm,
                    arm_thread,
                    hooks_gate,
                    cr_skeleton_detour,
                    ..
                } => {
                    unload_requested.store(true, Ordering::Release);
                    stop_arm.store(true, Ordering::Release);
                    if let Some(h) = arm_thread.take() {
                        let _ = h.join();
                    }
                    let skeleton = match cr_skeleton_detour
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .take()
                    {
                        Some(mut detour) => {
                            detour.uninstall();
                            CloseOutcome::Uninstalled
                        }
                        None => CloseOutcome::NothingInstalled,
                    };
                    if let Some(mut det) = detour.take() {
                        det.uninstall();
                    }
                    hooks_gate.close_and_uninstall();
                    let mut guard = shared_state.lock().unwrap_or_else(|p| p.into_inner());
                    if let Some(mut st) = guard.take() {
                        st.session
                            .shutdown_after_fiber("DirectRage", skeleton, status);
                    }
                }
                CoreSessionKind::ScriptHookFiber {
                    meta,
                    state,
                    slot,
                    closed,
                    hooks_gate,
                    stop_arm,
                    arm_thread,
                    ..
                } => {
                    stop_arm.store(true, Ordering::Release);
                    if let Some(h) = arm_thread.take() {
                        let _ = h.join();
                    }
                    // Closing takes a mutex and may uninstall a hook. Keep it off the fiber.
                    let skeleton = *closed.get_or_init(|| slot.close());
                    hooks_gate.close_and_uninstall();
                    let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                    st.shut_down = true;
                    if let Some(mut session) = st.session.take() {
                        session.shutdown_after_fiber("ScriptHookFiber", skeleton, status);
                    } else if let Ok(log) = crate::StructuredFileLogger::new(
                        &meta.logs_dir,
                        crate::DEFAULT_MAX_LOG_BYTES,
                    ) {
                        let _ = log.log(
                            "INFO",
                            "shutdown",
                            &format!("ScriptHookFiber NotNeeded, skeleton_hook={skeleton:?}"),
                        );
                    }
                }
                CoreSessionKind::StubFallback {
                    stop,
                    worker,
                    logs_dir,
                } => {
                    stop.store(true, Ordering::Release);
                    if !worker.take().is_some_and(|h| h.join().is_ok()) {
                        if let Ok(log) =
                            crate::StructuredFileLogger::new(logs_dir, crate::DEFAULT_MAX_LOG_BYTES)
                        {
                            let _ = log.log(
                                "ERROR",
                                "shutdown",
                                "StubFallback Failed: worker unavailable or panicked",
                            );
                        }
                    }
                }
            }
        }
        // A hook may have tripped after the last fiber tick. Publish it before
        // discarding this generation's gate and the permanent host callback.
        backlot_native::shim_host::publish_trip_and_clear_shim_host();
        crate::LIFECYCLE.mark_stopped();
    }));
}

#[no_mangle]
pub unsafe extern "C" fn backlot_core_headless_self_test(host: *const BacklotCoreHostV1) -> i32 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // The stub session below skips the executable check, so only a host
        // that declares itself a headless test may reach it.
        // SAFETY: a non-null host points at the caller's live host table.
        if host.is_null()
            || unsafe { (*host).flags } & backlot_bridge::HOST_FLAG_HEADLESS_TEST == 0
        {
            return -4;
        }
        if backlot_native::shim_host::register_shim_host(host).is_err() {
            return -1;
        }
        let report = crate::run_boot_selftest();
        if !report.passed {
            backlot_native::shim_host::clear_shim_host();
            return -2;
        }

        let temp_root = std::env::temp_dir().join(format!(
            "backlot_core_headless_{}_{}",
            std::process::id(),
            crate::now_unix_ms()
        ));
        let _ = std::fs::create_dir_all(&temp_root);
        let mut ops = backlot_native::Win32Rage9Ops::stub_fallback();
        let gate = backlot_native::global_safety_gate();
        ops.bind_safety_gate(gate);
        let mut bridge = backlot_native::Rage9Bridge::new_strict(ops);
        bridge.bind_current_thread_as_script_fiber();

        let mut session =
            crate::LiveBootstrapSession::start_headless_self_test(bridge, temp_root.clone(), 0);
        session.bind_process_safety_gate(gate);
        session.set_core_metadata(1, Some("headless_test.dll".into()), 123, None);
        session.step_once();

        // An inert (refused) session has no IPC port; that is a failure here.
        let mut ipc_ok = false;
        if let Some(port) = session.ipc_port() {
            let line = String::from_utf8(
                backlot_bridge::encode_ipc_line(&StudioIpcRequest::Ping).unwrap_or_default(),
            )
            .unwrap_or_default();
            if !line.is_empty() {
                if let Ok(StudioIpcResponse::Pong { version: 1 }) =
                    crate::send_ipc_request(port, &StudioIpcRequest::Ping, Duration::from_secs(2))
                {
                    ipc_ok = true;
                } else {
                    ipc_ok = false;
                }
            }
            let _ = decode_ipc_line::<StudioIpcRequest>("{\"op\":\"ping\"}");
        }

        session.shutdown();
        backlot_native::shim_host::clear_shim_host();
        let _ = std::fs::remove_dir_all(&temp_root);
        if ipc_ok {
            0
        } else {
            -3
        }
    }))
    .unwrap_or(-99)
}

#[cfg(test)]
mod shutdown_tests {
    use super::*;

    #[test]
    fn direct_restore_distinguishes_unbound_retry_exhaustion_and_success() {
        let mut attempts = 0;
        assert_eq!(
            direct_restore_attempt(false, &mut attempts, || panic!("unbound fiber")),
            NOT_NEEDED
        );
        assert_eq!(attempts, 0);
        for expected in [PENDING, PENDING, RESTORE_FAILED] {
            assert_eq!(
                direct_restore_attempt(true, &mut attempts, || false),
                expected
            );
        }
        assert_eq!(attempts, 3);
        assert_eq!(direct_restore_attempt(true, &mut 0, || true), PREPARED);
    }

    #[test]
    fn scripthook_preparation_busy_or_poisoned_state_is_failure_without_timeout() {
        let state = Arc::new(Mutex::new(ScriptHookState {
            session: None,
            restored: false,
            shut_down: false,
        }));
        let stop_arm = Arc::new(AtomicBool::new(false));
        let slot = Arc::new(DeferredHookSlot::new());
        let mut core = CoreInstance {
            kind: CoreSessionKind::ScriptHookFiber {
                meta: CoreMeta {
                    game_root: PathBuf::new(),
                    exe_name: String::new(),
                    logs_dir: PathBuf::new(),
                    core_generation: 1,
                    core_dll_path: None,
                    loaded_unix_ms: 0,
                    last_reload_error: None,
                },
                state: state.clone(),
                slot: slot.clone(),
                closed: OnceLock::new(),
                hooks_gate: Arc::new(ProcessHooksGate::default()),
                stop_arm: stop_arm.clone(),
                arm_thread: None,
            },
            preparation: AtomicU8::new(PENDING),
        };
        let ptr = std::ptr::from_mut(&mut core).cast();
        let prepare = || unsafe {
            backlot_core_prepare_unload_on_fiber(ptr);
            backlot_core_preparation_status(ptr)
        };
        let guard = state.lock().unwrap();
        assert_eq!(prepare(), RESTORE_FAILED);
        assert!(stop_arm.load(Ordering::Acquire));
        assert!(!slot.park(None), "supervisor closed the slot before drain");
        drop(guard);
        assert_eq!(prepare(), NOT_NEEDED);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = state.lock().unwrap();
            panic!("simulate failed fiber");
        }));
        assert_eq!(prepare(), RESTORE_FAILED);
    }
}
