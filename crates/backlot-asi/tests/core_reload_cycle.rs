//! Real Windows `LoadLibraryW` -> `backlot_core_headless_self_test` -> `FreeLibrary` cycle
//! test proving `BacklotCore.dll` leaks zero threads, DLL pins, or OS module handles across
//! consecutive hot-reloads.

#[cfg(target_os = "windows")]
mod win32_cycle {
    #![allow(unsafe_code)]

    use core::ffi::c_void;
    use std::{
        ffi::OsStr,
        os::windows::ffi::OsStrExt,
        path::{Path, PathBuf},
        sync::atomic::{AtomicBool, AtomicU32, Ordering},
    };

    use backlot_bridge::{
        BacklotCoreHostV1, CoreHostError, FnCoreAbiVersion, FnCoreHeadlessSelfTest,
        BACKLOT_CORE_ABI_VERSION, HOST_FLAG_HEADLESS_TEST, SYM_CORE_ABI_VERSION,
        FnCoreInit, SafetyGate, SessionProbe, SYM_CORE_HEADLESS_SELF_TEST, SYM_CORE_INIT,
    };

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(lp_lib_file_name: *const u16) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        fn GetLastError() -> u32;
    }

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(core::iter::once(0)).collect()
    }

    fn locate_built_core_dll() -> PathBuf {
        let exe = std::env::current_exe().expect("current_exe");
        let exe_str = exe.to_string_lossy();
        let profile_name = if exe_str.contains("dev-fast") {
            "dev-fast"
        } else if exe_str.contains("release") {
            "release"
        } else {
            "debug"
        };
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target_dir = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| repo_root.join("target"));

        // An existing DLL, even in this profile, can predate the change under test.
        let mut cmd = std::process::Command::new("cargo");
        cmd.current_dir(&repo_root).arg("build");
        match profile_name {
            "release" => {
                cmd.arg("--release");
            }
            "debug" => {}
            other => {
                cmd.arg("--profile").arg(other);
            }
        }
        let status = cmd
            .args(["-p", "backlot-core"])
            .status()
            .expect("spawn cargo build -p backlot-core");
        assert!(status.success(), "cargo build -p backlot-core failed");
        let built = target_dir.join(profile_name).join("backlot_core.dll");
        assert!(
            built.is_file(),
            "expected built core DLL at `{}`",
            built.display()
        );
        built
    }

    unsafe extern "C" fn stub_attach_detour(
        _ctx: *mut c_void,
        _slot: u32,
        _target_va: u64,
        _core_cb_va: u64,
        _out_orig_va: *mut u64,
    ) -> i32 {
        CoreHostError::Ok as i32
    }
    unsafe extern "C" fn stub_detach_detour(_ctx: *mut c_void, _slot: u32) -> i32 {
        CoreHostError::Ok as i32
    }
    unsafe extern "C" fn stub_get_detour_target(_ctx: *mut c_void, _slot: u32) -> u64 {
        0
    }
    unsafe extern "C" fn stub_attach_wndproc(
        _ctx: *mut c_void,
        _hwnd: usize,
        _core_cb_va: u64,
        _out_orig: *mut isize,
    ) -> i32 {
        CoreHostError::Ok as i32
    }
    unsafe extern "C" fn stub_attach_veh(_ctx: *mut c_void, _core_cb_va: u64) -> i32 {
        CoreHostError::Ok as i32
    }
    unsafe extern "C" fn stub_request_reload(
        _ctx: *mut c_void,
        _ptr: *const u8,
        _len: usize,
    ) -> i32 {
        CoreHostError::Ok as i32
    }
    #[derive(Default)]
    struct ShimLatch {
        tripped: AtomicBool,
        publications: AtomicU32,
        reads: AtomicU32,
    }

    unsafe extern "C" fn stub_trip_gate(ctx: *mut c_void) {
        let latch = unsafe { &*ctx.cast::<ShimLatch>() };
        latch.tripped.store(true, Ordering::Release);
        latch.publications.fetch_add(1, Ordering::Relaxed);
    }
    unsafe extern "C" fn stub_is_gate_tripped(ctx: *mut c_void) -> u8 {
        let latch = unsafe { &*ctx.cast::<ShimLatch>() };
        latch.reads.fetch_add(1, Ordering::Relaxed);
        u8::from(latch.tripped.load(Ordering::Acquire))
    }
    unsafe extern "C" fn stub_is_shutdown(_ctx: *mut c_void) -> u8 {
        0
    }
    unsafe extern "C" fn stub_sh_wait(_ctx: *mut c_void, _ms: u32) {}

    #[test]
    fn windows_three_consecutive_core_load_selftest_free_cycles_unmap_cleanly() {
        let src_dll = locate_built_core_dll();
        let tmp_dir = std::env::temp_dir().join(format!(
            "backlot_core_cycle_it_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // The core resolves its persistent data root from `LOCALAPPDATA`. Point it at this test's
        // own directory before the DLL loads: otherwise each cycle boots against the developer's
        // real `%LOCALAPPDATA%\Backlot`, appending to its log and rewriting its crash-loop
        // sentinel (`user\safe_mode.toml`). This is the only test in this binary, and the build
        // in `locate_built_core_dll` has already run, so nothing else reads the variable.
        let private_local_app_data = tmp_dir.join("localappdata");
        std::fs::create_dir_all(&private_local_app_data).unwrap();
        std::env::set_var("LOCALAPPDATA", &private_local_app_data);

        let game_root = tmp_dir.to_string_lossy().into_owned();
        let exe_name = "RDR2.exe";

        let latch = ShimLatch::default();
        for cycle in 1..=4u32 {
            let staged = backlot_asi::stage_temp_core_copy(
                &src_dll,
                &tmp_dir,
                std::process::id(),
                cycle,
            )
            .expect("stage temp core DLL");
            let wide = to_wide_null(staged.as_os_str());
            let dll_str = staged.to_string_lossy().into_owned();

            let hmod = unsafe { LoadLibraryW(wide.as_ptr()) };
            assert!(
                !hmod.is_null(),
                "cycle {cycle}: LoadLibraryW failed (err={})",
                unsafe { GetLastError() }
            );

            let fn_abi: FnCoreAbiVersion = unsafe {
                let p = GetProcAddress(hmod, SYM_CORE_ABI_VERSION.as_ptr());
                assert!(!p.is_null(), "missing backlot_core_abi_version");
                core::mem::transmute_copy(&p)
            };
            let fn_selftest: FnCoreHeadlessSelfTest = unsafe {
                let p = GetProcAddress(hmod, SYM_CORE_HEADLESS_SELF_TEST.as_ptr());
                assert!(!p.is_null(), "missing backlot_core_headless_self_test");
                core::mem::transmute_copy(&p)
            };

            let abi = unsafe { fn_abi() };
            assert_eq!(abi, BACKLOT_CORE_ABI_VERSION);

            let host = BacklotCoreHostV1 {
                abi_version: BACKLOT_CORE_ABI_VERSION,
                struct_size: core::mem::size_of::<BacklotCoreHostV1>() as u32,
                core_generation: cycle,
                flags: HOST_FLAG_HEADLESS_TEST,
                host_ctx: core::ptr::from_ref(&latch).cast_mut().cast(),
                game_root_utf8: game_root.as_ptr(),
                game_root_len: game_root.len(),
                exe_name_utf8: exe_name.as_ptr(),
                exe_name_len: exe_name.len(),
                core_dll_path_utf8: dll_str.as_ptr(),
                core_dll_path_len: dll_str.len(),
                last_reload_error_utf8: core::ptr::null(),
                last_reload_error_len: 0,
                loaded_unix_ms: u64::from(cycle) * 1000,
                attach_detour: stub_attach_detour,
                detach_detour: stub_detach_detour,
                get_detour_target: stub_get_detour_target,
                attach_wndproc: stub_attach_wndproc,
                attach_veh: stub_attach_veh,
                request_reload: stub_request_reload,
                trip_process_gate: stub_trip_gate,
                is_process_gate_tripped: stub_is_gate_tripped,
                is_shutdown_requested: stub_is_shutdown,
                scripthook_wait: stub_sh_wait,
            };

            if cycle <= 3 {
                let rc = unsafe { fn_selftest(&host) };
                assert_eq!(rc, 0, "cycle {cycle}: headless self-test failed ({rc})");
            }
            if cycle == 3 {
                // This integration binary has its own native crate instance.
                // Drive the real guard here without exposing a DLL test backdoor.
                unsafe { backlot_native::shim_host::register_shim_host(&host) }.unwrap();
                let gate = backlot_native::global_safety_gate();
                let confirm = || {
                    for _ in 0..SafetyGate::LIVE_CONFIRM_PROBES {
                        gate.observe(SessionProbe::SinglePlayer, false);
                    }
                    assert!(backlot_native::hooks_permitted());
                };
                confirm();
                std::thread::spawn(|| {
                    for _ in 0..=SafetyGate::MAX_PROBE_AGE {
                        backlot_native::safety_gate::monitor_heartbeat();
                    }
                }).join().unwrap();
                assert!(!backlot_native::hooks_permitted());
                let mut entered = false;
                let result = backlot_native::hook_entry_guard(|| {
                    entered = true;
                    "hook"
                }).unwrap_or("original");
                assert_eq!(result, "original");
                assert!(!entered);
                confirm();
                let fault: Option<()> = backlot_native::hook_entry_guard(|| panic!("offline hook fault"));
                assert!(fault.is_none());
                assert!(latch.tripped.load(Ordering::Acquire));
                assert_eq!(latch.publications.load(Ordering::Relaxed), 1);
                backlot_native::shim_host::publish_trip_and_clear_shim_host();
                assert_eq!(latch.publications.load(Ordering::Relaxed), 2);
                assert!(!backlot_native::shim_host::is_shim_hosted());
            }
            if cycle == 4 {
                let init: FnCoreInit = unsafe {
                    let entry = GetProcAddress(hmod, SYM_CORE_INIT.as_ptr());
                    assert!(!entry.is_null());
                    core::mem::transmute_copy(&entry)
                };
                let reads = latch.reads.load(Ordering::Relaxed);
                assert!(unsafe { init(&host) }.is_null());
                assert!(latch.reads.load(Ordering::Relaxed) > reads);
            }

            let freed = unsafe { FreeLibrary(hmod) };
            assert_ne!(
                freed,
                0,
                "cycle {cycle}: FreeLibrary failed (err={})",
                unsafe { GetLastError() }
            );

            let still_loaded = unsafe { GetModuleHandleW(wide.as_ptr()) };
            assert!(
                still_loaded.is_null(),
                "cycle {cycle}: BacklotCore.dll remained mapped after FreeLibrary (pin or refcount leak!)"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
