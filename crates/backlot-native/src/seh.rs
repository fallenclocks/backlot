//! Windows Structured Exception Handling (SEH) containment for native / pointer calls.
//!
//! Pairs an MSVC `__try`/`__except` C-shim (`c_src/seh_shim.c`) with a thread-local guard
//! queried by `backlot-asi`'s Vectored Exception Handler so expected SEH-caught faults never
//! trigger false crash minidumps.

#![allow(unsafe_code)]

use core::cell::Cell;
#[cfg(target_os = "windows")]
use core::ffi::c_void;
use core::fmt;

std::thread_local! {
    static SEH_GUARD_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Hardware exception caught by an active MSVC SEH block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SehFault {
    pub exception_code: u32,
    pub exception_address: usize,
}

impl fmt::Display for SehFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Win32 SEH exception 0x{:08X} at 0x{:X}",
            self.exception_code, self.exception_address
        )
    }
}

impl std::error::Error for SehFault {}

struct SehDepthGuard;

impl SehDepthGuard {
    fn enter() -> Self {
        SEH_GUARD_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_add(1));
        });
        Self
    }
}

impl Drop for SehDepthGuard {
    fn drop(&mut self) {
        SEH_GUARD_DEPTH.with(|depth| {
            depth.set(depth.get().saturating_sub(1));
        });
    }
}

/// Returns `true` when the calling OS thread is currently executing inside `try_seh` /
/// `seh_probe_read_u64`. `backlot-asi`'s VEH crash handler checks this flag so expected
/// SEH-caught probes do not emit crash dumps.
pub fn is_seh_guard_active_on_current_thread() -> bool {
    SEH_GUARD_DEPTH.with(|depth| depth.get() > 0)
}

#[cfg(target_os = "windows")]
extern "C" {
    fn backlot_seh_try_call(
        thunk: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
        out_exception_code: *mut u32,
        out_exception_addr: *mut usize,
    ) -> i32;

    fn backlot_seh_probe_read_u64(
        ptr: *const u64,
        out_value: *mut u64,
        out_exception_code: *mut u32,
        out_exception_addr: *mut usize,
    ) -> i32;
}

#[cfg(target_os = "windows")]
struct ThunkState<F, R> {
    func: Option<F>,
    result: Option<std::thread::Result<R>>,
}

#[cfg(target_os = "windows")]
unsafe extern "C" fn seh_thunk<F, R>(ctx: *mut c_void)
where
    F: FnOnce() -> R,
{
    let state = &mut *ctx.cast::<ThunkState<F, R>>();
    if let Some(f) = state.func.take() {
        state.result = Some(std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)));
    }
}

// Include worker threads and exceptions caught before a native result is
// reduced to Option. Attribution to a particular actor would be unsound.
static CAUGHT_FAULTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(crate) fn caught_fault_count() -> u64 {
    CAUGHT_FAULTS.load(std::sync::atomic::Ordering::Relaxed)
}

/// Execute `f` inside an MSVC `__try`/`__except` block (on Windows) with the thread-local
/// VEH cooperation guard active.
///
/// Rust panics inside `f` are caught before returning across the `extern "C"` boundary and
/// resumed once the SEH block exits cleanly.
pub fn try_seh<R, F: FnOnce() -> R>(f: F) -> Result<R, SehFault> {
    let guard = SehDepthGuard::enter();

    #[cfg(target_os = "windows")]
    {
        let mut state = ThunkState {
            func: Some(f),
            result: None,
        };
        let mut code: u32 = 0;
        let mut addr: usize = 0;
        // SAFETY: `seh_thunk::<F, R>` operates strictly on `state` which outlives the C call.
        let rc = unsafe {
            backlot_seh_try_call(
                seh_thunk::<F, R>,
                (&mut state as *mut ThunkState<F, R>).cast::<c_void>(),
                &mut code,
                &mut addr,
            )
        };
        drop(guard);
        if rc != 0 {
            CAUGHT_FAULTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return Err(SehFault {
                exception_code: code,
                exception_address: addr,
            });
        }
        match state.result.take() {
            Some(Ok(val)) => Ok(val),
            Some(Err(payload)) => std::panic::resume_unwind(payload),
            None => Err(SehFault {
                exception_code: code,
                exception_address: addr,
            }),
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let val = f();
        drop(guard);
        Ok(val)
    }
}

/// Safely probe an arbitrary `u64` address inside the SEH C-shim.
///
/// # Safety
/// Caller must ensure `ptr` is either valid or a non-canonical/unmapped address rather than
/// torn/concurrently freed Rust heap memory.
pub unsafe fn seh_probe_read_u64(ptr: *const u64) -> Result<u64, SehFault> {
    let _guard = SehDepthGuard::enter();

    #[cfg(target_os = "windows")]
    {
        let mut value: u64 = 0;
        let mut code: u32 = 0;
        let mut addr: usize = 0;
        let rc = unsafe { backlot_seh_probe_read_u64(ptr, &mut value, &mut code, &mut addr) };
        if rc == 0 {
            Ok(value)
        } else {
            CAUGHT_FAULTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(SehFault {
                exception_code: code,
                exception_address: addr,
            })
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        if ptr.is_null() {
            return Err(SehFault {
                exception_code: 0xC000_0005,
                exception_address: 0,
            });
        }
        Ok(unsafe { core::ptr::read_volatile(ptr) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seh_guard_depth_is_scoped_and_reentrant() {
        assert!(!is_seh_guard_active_on_current_thread());
        let outer = try_seh(|| {
            assert!(is_seh_guard_active_on_current_thread());
            let inner = try_seh(|| {
                assert!(is_seh_guard_active_on_current_thread());
                42u32
            })
            .expect("inner try_seh succeeds");
            assert!(is_seh_guard_active_on_current_thread());
            inner + 1
        })
        .expect("outer try_seh succeeds");
        assert_eq!(outer, 43);
        assert!(!is_seh_guard_active_on_current_thread());
    }

    #[test]
    fn seh_guard_resets_even_when_closure_panics() {
        let res = std::panic::catch_unwind(|| {
            let _ = try_seh::<(), _>(|| panic!("expected panic inside try_seh"));
        });
        assert!(res.is_err());
        assert!(!is_seh_guard_active_on_current_thread());
    }

    #[test]
    fn seh_probe_reads_valid_stack_value_and_handles_null() {
        let val: u64 = 0x1122_3344_5566_7788;
        // SAFETY: `val` is initialized on the current stack frame.
        let read_back = unsafe { seh_probe_read_u64(&val) }.expect("valid probe succeeds");
        assert_eq!(read_back, val);

        #[cfg(target_os = "windows")]
        {
            // First 64 KiB is always unmapped on Win32; MSVC SEH catches the access violation.
            let bad = 0x10usize as *const u64;
            let err = unsafe { seh_probe_read_u64(bad) }.expect_err("unmapped address must fault");
            assert_eq!(err.exception_code, 0xC000_0005);
            assert!(!is_seh_guard_active_on_current_thread());
        }
    }
}
