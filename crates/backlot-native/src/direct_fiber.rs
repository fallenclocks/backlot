//! Self-reliant Direct-RAGE script-fiber bootstrap (zero third-party `ScriptHookRDR2.dll`).
//!
//! Extracts canonical RAGE native handlers directly from the live decrypted host PE image
//! (`extract_canonical_native_handlers_from_pe`) and installs an `iced-x86` W^X detour on
//! `PLAYER_PED_ID` so Backlot executes strictly on the host game's real RAGE script fiber,
//! deduplicated once per game frame via `GET_FRAME_COUNT` and protected by MSVC SEH +
//! `catch_unwind`.

use crate::{LiveNativeHandlerTable, NativeDumpEntry};

/// Discover and populate a [`LiveNativeHandlerTable`] directly from the live host process PE image
/// (`image_base`) with zero hardcoded offsets and zero third-party script hooks.
///
/// Fails closed if fewer than `100` canonical RAGE native registration sites are found.
pub fn discover_live_direct_natives(
    image_base: u64,
) -> Result<(LiveNativeHandlerTable, Vec<NativeDumpEntry>), String> {
    #[cfg(target_os = "windows")]
    {
        if image_base == 0 {
            return Err("live image_base is 0".into());
        }
        let reader = backlot_scan::memory::win32::Win32ProcessMemoryReader;
        let image = backlot_scan::dump_pe_module(&reader, image_base)
            .map_err(|e| format!("failed to read live PE image at 0x{image_base:x}: {e}"))?;
        let pe = backlot_scan::PeImageView::parse(&image, true)
            .map_err(|e| format!("live PE parse failed: {e}"))?;
        let entries = crate::extract_canonical_native_handlers_from_pe(&pe);
        if entries.len() < 100 {
            return Err(format!(
                "only {} canonical native registration(s) extracted (expected >= 100)",
                entries.len()
            ));
        }
        let mut table = LiveNativeHandlerTable::new();
        #[allow(unsafe_code)]
        let loaded = unsafe { table.load_from_dump_entries(image_base, &entries) };
        if loaded < 100 {
            return Err(format!("loaded only {loaded} live native handler(s)"));
        }
        Ok((table, entries))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = image_base;
        Err("live PE native extraction is only supported on Windows".into())
    }
}

/// Active self-reliant `iced-x86` W^X detour on a host script-fiber native (e.g., `PLAYER_PED_ID`).
#[derive(Debug)]
pub struct DirectScriptFiberDetour {
    trampoline_va: u64,
    #[cfg(target_os = "windows")]
    installed: Option<win32::InstalledDirectFiberDetour>,
}

impl DirectScriptFiberDetour {
    /// Install a W^X `iced-x86` detour on `target_va` invoking `on_fiber_tick(player_ped)` on the
    /// host RAGE script fiber whenever `orig(ctx)` returns a non-zero `player_ped` handle.
    ///
    /// Callers should call [`Self::activate`] once the session state referenced by `on_fiber_tick`
    /// is fully initialized, and may point `direct_natives[PLAYER_PED_ID]` to
    /// [`Self::trampoline_va`] to bypass hook re-entry on self-invocations.
    pub fn install(
        target_va: u64,
        on_fiber_tick: Box<dyn FnMut(u32) + Send + 'static>,
    ) -> Result<Self, String> {
        #[cfg(target_os = "windows")]
        {
            let installed = win32::InstalledDirectFiberDetour::install(target_va, on_fiber_tick)?;
            let trampoline_va = installed.trampoline_va();
            Ok(Self {
                trampoline_va,
                installed: Some(installed),
            })
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = (target_va, on_fiber_tick);
            Err("DirectScriptFiberDetour is only supported on Windows".into())
        }
    }

    /// Virtual address of the relocated `iced-x86` trampoline invoking the original native.
    pub fn trampoline_va(&self) -> u64 {
        self.trampoline_va
    }

    /// Enable invoking the registered fiber callback on subsequent script-fiber calls.
    pub fn activate(&self) {
        #[cfg(target_os = "windows")]
        win32::set_direct_fiber_active(true);
    }

    /// Pause callback execution and restore the original prologue bytes cleanly.
    pub fn uninstall(&mut self) {
        #[cfg(target_os = "windows")]
        if let Some(mut det) = self.installed.take() {
            det.uninstall();
        }
    }
}

impl Drop for DirectScriptFiberDetour {
    fn drop(&mut self) {
        self.uninstall();
    }
}

#[cfg(target_os = "windows")]
mod win32 {
    #![allow(unsafe_code)]

    use std::sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        Mutex, OnceLock,
    };

    use crate::{build_abs_jmp_detour, detour, seh, ScrNativeCallContext};

    type FiberTickCb = Box<dyn FnMut(u32) + Send + 'static>;

    static ORIG_TRAMPOLINE_VA: AtomicU64 = AtomicU64::new(0);
    static IN_FIBER_HOOK: AtomicBool = AtomicBool::new(false);
    static IN_FLIGHT_FIBER_CALLS: AtomicU32 = AtomicU32::new(0);
    static FIBER_ACTIVE: AtomicBool = AtomicBool::new(false);
    static FIBER_CALLBACK: OnceLock<Mutex<Option<FiberTickCb>>> = OnceLock::new();

    pub fn set_direct_fiber_active(active: bool) {
        FIBER_ACTIVE.store(active, Ordering::Release);
    }

    unsafe extern "C" fn direct_fiber_detour_entry(ctx: *mut ScrNativeCallContext) {
        IN_FLIGHT_FIBER_CALLS.fetch_add(1, Ordering::AcqRel);

        let orig_va = ORIG_TRAMPOLINE_VA.load(Ordering::Acquire);
        if orig_va != 0 {
            let orig: unsafe extern "C" fn(*mut ScrNativeCallContext) =
                core::mem::transmute::<usize, unsafe extern "C" fn(*mut ScrNativeCallContext)>(
                    orig_va as usize,
                );
            orig(ctx);
        }

        if FIBER_ACTIVE.load(Ordering::Acquire)
            && IN_FIBER_HOOK
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            // Read the return slot inside `try_seh` (zero `Drop` guards inside `try_seh`).
            let player_ped = seh::try_seh(|| {
                if !ctx.is_null() && !(*ctx).return_value.is_null() {
                    (*(*ctx).return_value) as u32
                } else {
                    0
                }
            })
            .unwrap_or(0);

            // Lock `FIBER_CALLBACK` strictly OUTSIDE `seh::try_seh` so an SEH fault inside `cb`
            // never skips `MutexGuard::drop` and never deadlocks the script fiber.
            if player_ped != 0 {
                if let Some(cell) = FIBER_CALLBACK.get() {
                    if let Ok(mut guard) = cell.try_lock() {
                        if let Some(cb) = guard.as_mut() {
                            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                let _ = seh::try_seh(|| {
                                    cb(player_ped);
                                });
                            }));
                        }
                    }
                }
            }

            IN_FIBER_HOOK.store(false, Ordering::Release);
        }

        IN_FLIGHT_FIBER_CALLS.fetch_sub(1, Ordering::Release);
    }

    #[derive(Debug)]
    pub struct InstalledDirectFiberDetour {
        target_va: u64,
        trampoline_va: u64,
        original_bytes: Vec<u8>,
        shim_hosted: bool,
    }

    impl InstalledDirectFiberDetour {
        pub fn install(target_va: u64, on_fiber_tick: FiberTickCb) -> Result<Self, String> {
            if target_va == 0 {
                return Err("target_va is 0".into());
            }

            FIBER_ACTIVE.store(false, Ordering::Release);
            let cell = FIBER_CALLBACK.get_or_init(|| Mutex::new(None));
            if crate::shim_host::is_shim_hosted() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = Some(on_fiber_tick);
                }
                if let Some(res) = crate::shim_host::shim_attach_detour_into_u64(
                    backlot_bridge::DetourSlotId::DirectFiber,
                    target_va,
                    direct_fiber_detour_entry as *const () as usize as u64,
                    &ORIG_TRAMPOLINE_VA,
                ) {
                    let trampoline_va = match res {
                        Ok(v) => v,
                        Err(e) => {
                            if let Ok(mut guard) = cell.lock() {
                                *guard = None;
                            }
                            return Err(e);
                        }
                    };
                    return Ok(Self {
                        target_va,
                        trampoline_va,
                        original_bytes: Vec::new(),
                        shim_hosted: true,
                    });
                }
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
                return Err("shim host cleared concurrently during DirectFiber attach".into());
            }

            let prologue = unsafe { detour::win32::read_code_prologue_32(target_va) }.map_err(
                |fault| format!("SEH fault reading direct-fiber prologue at 0x{target_va:x}: {fault}"),
            )?;

            let trampoline_ptr = unsafe { detour::win32::alloc_trampoline_near(target_va, 128) };
            if trampoline_ptr.is_null() {
                return Err("VirtualAlloc failed for direct script-fiber trampoline".into());
            }
            let trampoline_va = trampoline_ptr as usize as u64;

            let patch = build_abs_jmp_detour(
                target_va,
                direct_fiber_detour_entry as *const () as usize as u64,
                &prologue,
                trampoline_va,
            )
            .map_err(|e| format!("iced-x86 prologue relocation failed at 0x{target_va:x}: {e}"))?;

            if patch.trampoline_bytes.len() > 128 {
                return Err(format!(
                    "relocated trampoline too large ({} bytes)",
                    patch.trampoline_bytes.len()
                ));
            }

            unsafe {
                core::ptr::copy_nonoverlapping(
                    patch.trampoline_bytes.as_ptr(),
                    trampoline_ptr,
                    patch.trampoline_bytes.len(),
                );
                if !detour::win32::finalize_trampoline_rx(trampoline_ptr, 128) {
                    return Err("VirtualProtect(PAGE_EXECUTE_READ) failed on trampoline".into());
                }
            }

            FIBER_ACTIVE.store(false, Ordering::Release);
            // Publish the trampoline BEFORE the jump is written: the entry is only reachable
            // through the jump, so it can never observe an empty slot
            // (`detour::publish_trampoline`, rule 1).
            let previous_trampoline = ORIG_TRAMPOLINE_VA.swap(trampoline_va, Ordering::AcqRel);

            let cell = FIBER_CALLBACK.get_or_init(|| Mutex::new(None));
            if let Ok(mut guard) = cell.lock() {
                *guard = Some(on_fiber_tick);
            }

            let patched =
                unsafe { detour::win32::write_code_patch_guarded(target_va, &patch.patch_bytes) };
            if let Err(e) = patched {
                // The jump was never written, so the entry did not become reachable through
                // this install: put back what the slot held (zero, or an older valid trampoline).
                ORIG_TRAMPOLINE_VA.store(previous_trampoline, Ordering::Release);
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
                return Err(format!("write_code_patch failed at 0x{target_va:x}: {e}"));
            }

            Ok(Self {
                target_va,
                trampoline_va,
                original_bytes: patch.original_bytes,
                shim_hosted: false,
            })
        }

        pub fn trampoline_va(&self) -> u64 {
            self.trampoline_va
        }

        pub fn uninstall(&mut self) {
            FIBER_ACTIVE.store(false, Ordering::Release);
            if self.shim_hosted {
                crate::shim_host::shim_detach_detour(backlot_bridge::DetourSlotId::DirectFiber);
            } else if self.target_va != 0
                && !self.original_bytes.is_empty()
                && unsafe { detour::win32::write_code_patch(self.target_va, &self.original_bytes) }
            {
                self.target_va = 0;
            }
            // 2. Wait up to 50 ms for any in-flight detour call to exit before dropping the
            //    callback.
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(50);
            let mut spins = 0u32;
            while IN_FLIGHT_FIBER_CALLS.load(Ordering::Acquire) != 0 {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                if spins < 64 {
                    core::hint::spin_loop();
                    spins += 1;
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            }
            if let Some(cell) = FIBER_CALLBACK.get() {
                if let Ok(mut guard) = cell.lock() {
                    *guard = None;
                }
            }
            // 3. `ORIG_TRAMPOLINE_VA` is deliberately NOT cleared and the trampoline is not
            //    freed: a thread that took the detour jump just before the restore, but has not
            //    incremented `IN_FLIGHT_FIBER_CALLS` yet, still needs it to reach the game's
            //    native (`detour::publish_trampoline`, rule 2). Callers also keep
            //    `trampoline_va()` in their direct-native table.
        }
    }
}
