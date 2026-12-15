//! Dynamic zero-static-link `ScriptHookRDR2.dll` host interop.
//!
//! Resolves `ScriptHookRDR2.dll`'s MSVC C++ PE exports lazily via `GetModuleHandleA` with an
//! on-demand `LoadLibraryA` fallback (never statically linking `.lib`) so `backlot_asi.asi` works
//! even when loaded before `ScriptHookRDR2.dll` and degrades cleanly when `ScriptHookRDR2.dll`
//! is absent or when running in pure direct-RAGE mode.

#![allow(unsafe_code)]

use core::ffi::c_void;
use std::fmt;

use crate::native_invoker::NativeStringArena;
use crate::seh::{try_seh, SehFault};

pub const EXP_SCRIPT_REGISTER: &[u8] = b"?scriptRegister@@YAXPEAUHINSTANCE__@@P6AXXZ@Z\0";
pub const EXP_SCRIPT_UNREGISTER: &[u8] = b"?scriptUnregister@@YAXPEAUHINSTANCE__@@@Z\0";
pub const EXP_SCRIPT_WAIT: &[u8] = b"?scriptWait@@YAXK@Z\0";
pub const EXP_NATIVE_INIT: &[u8] = b"?nativeInit@@YAX_K@Z\0";
pub const EXP_NATIVE_PUSH64: &[u8] = b"?nativePush64@@YAX_K@Z\0";
pub const EXP_NATIVE_CALL: &[u8] = b"?nativeCall@@YAPEA_KXZ\0";
pub const EXP_WORLD_GET_ALL_PEDS: &[u8] = b"?worldGetAllPeds@@YAHPEAHH@Z\0";
pub const EXP_WORLD_GET_ALL_VEHICLES: &[u8] = b"?worldGetAllVehicles@@YAHPEAHH@Z\0";
pub const EXP_GET_SCRIPT_HANDLE_BASE_ADDRESS: &[u8] = b"?getScriptHandleBaseAddress@@YAPEAEH@Z\0";
pub const EXP_GET_GLOBAL_PTR: &[u8] = b"?getGlobalPtr@@YAPEA_KH@Z\0";
pub const EXP_KEYBOARD_HANDLER_REGISTER: &[u8] = b"?keyboardHandlerRegister@@YAXP6AXKGEHHHH@Z@Z\0";
pub const EXP_KEYBOARD_HANDLER_UNREGISTER: &[u8] =
    b"?keyboardHandlerUnregister@@YAXP6AXKGEHHHH@Z@Z\0";

pub type ScriptMainFn = unsafe extern "C" fn();
pub type KeyboardHandlerFn = unsafe extern "C" fn(u32, u16, u8, i32, i32, i32, i32);

pub type FnScriptRegister = unsafe extern "C" fn(*mut c_void, ScriptMainFn);
pub type FnScriptUnregister = unsafe extern "C" fn(*mut c_void);
pub type FnScriptWait = unsafe extern "C" fn(u32);
pub type FnNativeInit = unsafe extern "C" fn(u64);
pub type FnNativePush64 = unsafe extern "C" fn(u64);
pub type FnNativeCall = unsafe extern "C" fn() -> *mut u64;
pub type FnWorldGetAllEntities = unsafe extern "C" fn(*mut i32, i32) -> i32;
pub type FnGetScriptHandleBaseAddress = unsafe extern "C" fn(i32) -> *mut u8;
pub type FnGetGlobalPtr = unsafe extern "C" fn(i32) -> *mut u64;
pub type FnKeyboardHandlerReg = unsafe extern "C" fn(KeyboardHandlerFn);

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleA(lp_module_name: *const u8) -> *mut c_void;
    fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
    fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
}

/// Resolved PE exports from an already-loaded `ScriptHookRDR2.dll`.
#[derive(Clone, Copy)]
pub struct ScriptHookRdr2Exports {
    pub module_base: usize,
    pub script_register: FnScriptRegister,
    pub script_unregister: FnScriptUnregister,
    pub script_wait: FnScriptWait,
    pub native_init: FnNativeInit,
    pub native_push64: FnNativePush64,
    pub native_call: FnNativeCall,
    pub world_get_all_peds: Option<FnWorldGetAllEntities>,
    pub world_get_all_vehicles: Option<FnWorldGetAllEntities>,
    pub get_script_handle_base_address: Option<FnGetScriptHandleBaseAddress>,
    pub get_global_ptr: Option<FnGetGlobalPtr>,
    pub keyboard_handler_register: Option<FnKeyboardHandlerReg>,
    pub keyboard_handler_unregister: Option<FnKeyboardHandlerReg>,
}

impl fmt::Debug for ScriptHookRdr2Exports {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptHookRdr2Exports")
            .field("module_base", &format_args!("0x{:X}", self.module_base))
            .field("has_world_get_all_peds", &self.world_get_all_peds.is_some())
            .field(
                "has_world_get_all_vehicles",
                &self.world_get_all_vehicles.is_some(),
            )
            .field(
                "has_handle_base",
                &self.get_script_handle_base_address.is_some(),
            )
            .field("has_global_ptr", &self.get_global_ptr.is_some())
            .field(
                "has_keyboard_handler",
                &self.keyboard_handler_register.is_some(),
            )
            .finish()
    }
}

#[cfg(target_os = "windows")]
unsafe fn resolve_required<T>(hmod: *mut c_void, sym: &[u8]) -> Option<T> {
    let proc = unsafe { GetProcAddress(hmod, sym.as_ptr()) };
    if proc.is_null() {
        return None;
    }
    Some(unsafe { core::mem::transmute_copy::<*mut c_void, T>(&proc) })
}

impl ScriptHookRdr2Exports {
    /// Attempt to resolve exports from `ScriptHookRDR2.dll`, falling back to `LoadLibraryA`
    /// if the DLL is present in the game directory but not yet mapped in the process.
    ///
    /// Safe to invoke from the detached worker thread or script fiber (never from `DllMain`).
    pub fn try_connect_loaded() -> Option<Self> {
        #[cfg(target_os = "windows")]
        unsafe {
            let mut hmod = GetModuleHandleA(c"ScriptHookRDR2.dll".as_ptr().cast::<u8>());
            if hmod.is_null() {
                hmod = LoadLibraryA(c"ScriptHookRDR2.dll".as_ptr().cast::<u8>());
            }
            if hmod.is_null() {
                return None;
            }
            Some(Self {
                module_base: hmod as usize,
                script_register: resolve_required(hmod, EXP_SCRIPT_REGISTER)?,
                script_unregister: resolve_required(hmod, EXP_SCRIPT_UNREGISTER)?,
                script_wait: resolve_required(hmod, EXP_SCRIPT_WAIT)?,
                native_init: resolve_required(hmod, EXP_NATIVE_INIT)?,
                native_push64: resolve_required(hmod, EXP_NATIVE_PUSH64)?,
                native_call: resolve_required(hmod, EXP_NATIVE_CALL)?,
                world_get_all_peds: resolve_required(hmod, EXP_WORLD_GET_ALL_PEDS),
                world_get_all_vehicles: resolve_required(hmod, EXP_WORLD_GET_ALL_VEHICLES),
                get_script_handle_base_address: resolve_required(
                    hmod,
                    EXP_GET_SCRIPT_HANDLE_BASE_ADDRESS,
                ),
                get_global_ptr: resolve_required(hmod, EXP_GET_GLOBAL_PTR),
                keyboard_handler_register: resolve_required(hmod, EXP_KEYBOARD_HANDLER_REGISTER),
                keyboard_handler_unregister: resolve_required(
                    hmod,
                    EXP_KEYBOARD_HANDLER_UNREGISTER,
                ),
            })
        }

        #[cfg(not(target_os = "windows"))]
        {
            None
        }
    }

    /// Construct an export table from explicit function pointers for headless testing.
    #[allow(clippy::too_many_arguments)]
    pub fn from_test_fns(
        script_register: FnScriptRegister,
        script_unregister: FnScriptUnregister,
        script_wait: FnScriptWait,
        native_init: FnNativeInit,
        native_push64: FnNativePush64,
        native_call: FnNativeCall,
    ) -> Self {
        Self {
            module_base: 0x1_0000,
            script_register,
            script_unregister,
            script_wait,
            native_init,
            native_push64,
            native_call,
            world_get_all_peds: None,
            world_get_all_vehicles: None,
            get_script_handle_base_address: None,
            get_global_ptr: None,
            keyboard_handler_register: None,
            keyboard_handler_unregister: None,
        }
    }

    /// ScriptHook owns the return slot. Prime it with a non-BOOL frame count,
    /// then require the same slot to survive nativeInit and change to zero.
    /// A positive answer vetoes even if the storage contract was inconclusive.
    ///
    /// # Safety
    /// Must run on the registered ScriptHook fiber, with no intervening calls.
    pub(crate) unsafe fn probe_session_bool(
        &self,
        frame_hash: u64,
        probe_hash: u64,
        tripped: impl Fn() -> bool,
    ) -> Result<Option<bool>, SehFault> {
        try_seh(|| unsafe {
            if tripped() {
                return None;
            }
            (self.native_init)(frame_hash);
            if tripped() {
                return None;
            }
            let slot = (self.native_call)();
            let frame = (!slot.is_null()).then(|| slot.cast::<u32>().read_unaligned());
            if tripped() {
                return None;
            }
            (self.native_init)(probe_hash);
            // The C SEH reader guards a possibly invalidated foreign pointer.
            let primed = frame.is_some_and(|value| {
                value > 1 && crate::seh::seh_probe_read_u64(slot)
                    .is_ok_and(|word| word as u32 == value)
            });
            if tripped() {
                return None;
            }
            let answer = (self.native_call)();
            if answer.is_null() {
                return None;
            }
            match answer.cast::<u32>().read_unaligned() {
                1 => Some(true),
                0 if primed && answer == slot => Some(false),
                _ => None,
            }
        })
    }

    /// Invoke a native returning up to 3 `u64` result slots under MSVC SEH protection.
    ///
    /// # Safety
    /// Caller must run strictly on a ScriptHookRDR2-registered script fiber and ensure any
    /// pointer arguments remain valid until `nativeCall` returns.
    pub unsafe fn invoke_raw_slots(
        &self,
        hash: u64,
        args: &[u64],
    ) -> Result<Option<[u64; 3]>, SehFault> {
        let init = self.native_init;
        let push = self.native_push64;
        let call = self.native_call;
        try_seh(|| unsafe {
            init(hash);
            for &arg in args {
                push(arg);
            }
            let ret_ptr = call();
            if ret_ptr.is_null() {
                None
            } else {
                Some([
                    core::ptr::read_unaligned(ret_ptr),
                    core::ptr::read_unaligned(ret_ptr.add(1)),
                    core::ptr::read_unaligned(ret_ptr.add(2)),
                ])
            }
        })
    }

    /// Enumerate live entity handles via `worldGetAllPeds` / `worldGetAllVehicles` under SEH.
    ///
    /// # Safety
    /// Must only be called on an active script fiber when RDR2 pools are initialized.
    pub unsafe fn world_get_all_peds(&self, capacity: usize) -> Vec<i32> {
        let Some(f) = self.world_get_all_peds else {
            return Vec::new();
        };
        let cap = capacity.clamp(1, 2048);
        let mut buf = vec![0i32; cap];
        let ptr = buf.as_mut_ptr();
        let count = try_seh(|| unsafe { f(ptr, cap as i32) }).unwrap_or(0);
        let valid_len = (count.max(0) as usize).min(cap);
        buf.truncate(valid_len);
        buf
    }

    /// Enumerate live vehicle handles via `worldGetAllVehicles` under SEH.
    ///
    /// # Safety
    /// Must only be called on an active script fiber when RDR2 pools are initialized.
    pub unsafe fn world_get_all_vehicles(&self, capacity: usize) -> Vec<i32> {
        let Some(f) = self.world_get_all_vehicles else {
            return Vec::new();
        };
        let cap = capacity.clamp(1, 2048);
        let mut buf = vec![0i32; cap];
        let ptr = buf.as_mut_ptr();
        let count = try_seh(|| unsafe { f(ptr, cap as i32) }).unwrap_or(0);
        let valid_len = (count.max(0) as usize).min(cap);
        buf.truncate(valid_len);
        buf
    }

    /// Format a static UTF-8 string into `VAR_STRING` handle inside an active script fiber.
    ///
    /// # Safety
    /// Caller must run strictly on an active ScriptHookRDR2 fiber.
    pub unsafe fn make_var_string(&self, arena: &mut NativeStringArena, text: &str) -> u64 {
        let fmt_ptr = arena.push_cstr("%s") as usize as u64;
        let text_ptr = arena.push_cstr(text) as usize as u64;
        // `VAR_STRING(10, "%s", text)` creates a temporary RAGE text string pointer usable by prompts.
        self.invoke_raw_slots(crate::rdr2_natives::VAR_STRING, &[10, fmt_ptr, text_ptr])
            .ok()
            .flatten()
            .map(|r| r[0])
            .unwrap_or(0)
    }
}

/// Convert a scalar `f32` argument into ScriptHookRDR2 64-bit native argument encoding.
#[inline]
pub fn arg_f32(v: f32) -> u64 {
    v.to_bits() as u64
}

/// Convert a signed 32-bit integer into ScriptHookRDR2 64-bit native argument encoding.
#[inline]
pub fn arg_i32(v: i32) -> u64 {
    v as u32 as u64
}

/// Convert a boolean into ScriptHookRDR2 64-bit native argument encoding.
#[inline]
pub fn arg_bool(v: bool) -> u64 {
    u64::from(v)
}

/// Decode a ScriptHookRDR2 `Vector3` result triplet returned by `nativeCall`.
#[inline]
pub fn decode_vec3(slots: [u64; 3]) -> [f32; 3] {
    [
        f32::from_bits(slots[0] as u32),
        f32::from_bits(slots[1] as u32),
        f32::from_bits(slots[2] as u32),
    ]
}

#[cfg(test)]
mod tests {
    use core::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static MOCK_HASH: AtomicU64 = AtomicU64::new(0);
    static MOCK_ARGS_COUNT: AtomicU64 = AtomicU64::new(0);
    static MOCK_RET_SLOTS: [AtomicU64; 3] =
        [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

    unsafe extern "C" fn mock_reg(_h: *mut c_void, _f: ScriptMainFn) {}
    unsafe extern "C" fn mock_unreg(_h: *mut c_void) {}
    unsafe extern "C" fn mock_wait(_ms: u32) {}
    unsafe extern "C" fn mock_init(hash: u64) {
        MOCK_HASH.store(hash, Ordering::SeqCst);
        MOCK_ARGS_COUNT.store(0, Ordering::SeqCst);
    }
    unsafe extern "C" fn mock_push(val: u64) {
        let idx = MOCK_ARGS_COUNT.fetch_add(1, Ordering::SeqCst);
        if idx < 3 {
            MOCK_RET_SLOTS[idx as usize].store(val, Ordering::SeqCst);
        }
    }
    unsafe extern "C" fn mock_call() -> *mut u64 {
        MOCK_RET_SLOTS[0].as_ptr()
    }

    #[test]
    fn scripthook_export_constants_are_nul_terminated() {
        for sym in [
            EXP_SCRIPT_REGISTER,
            EXP_SCRIPT_UNREGISTER,
            EXP_SCRIPT_WAIT,
            EXP_NATIVE_INIT,
            EXP_NATIVE_PUSH64,
            EXP_NATIVE_CALL,
            EXP_WORLD_GET_ALL_PEDS,
            EXP_WORLD_GET_ALL_VEHICLES,
            EXP_GET_SCRIPT_HANDLE_BASE_ADDRESS,
            EXP_GET_GLOBAL_PTR,
            EXP_KEYBOARD_HANDLER_REGISTER,
            EXP_KEYBOARD_HANDLER_UNREGISTER,
        ] {
            assert_eq!(sym.last(), Some(&0));
        }
    }

    #[test]
    fn mock_scripthook_native_roundtrip_and_vec3_decoding() {
        let exports = ScriptHookRdr2Exports::from_test_fns(
            mock_reg,
            mock_unreg,
            mock_wait,
            mock_init,
            mock_push,
            mock_call,
        );
        let slots = unsafe { exports.invoke_raw_slots(0x1234, &[arg_f32(12.5)]) }
            .expect("invoke_raw_slots succeeds")
            .expect("non-null result");
        assert_eq!(MOCK_HASH.load(Ordering::SeqCst), 0x1234);
        assert_eq!(MOCK_ARGS_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(decode_vec3(slots)[0], 12.5);
        unsafe extern "C" fn null_call() -> *mut u64 {
            core::ptr::null_mut()
        }
        let mut exports = exports;
        exports.native_call = null_call;
        assert_eq!(unsafe { exports.invoke_raw_slots(0x1234, &[]) }, Ok(None));
    }
}
