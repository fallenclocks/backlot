#![allow(unsafe_code)]

//! Standalone C-ABI shared menu ASI (`backlot-menu-asi`) backed by [`backlot_menu::MenuHost`].
//!
//! All `extern "C"` exports trap panics via `std::panic::catch_unwind`, validate
//! pointer/length/UTF-8 bounds before reading foreign memory, and serialize access
//! through a process-wide `Mutex<MenuHost>`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Mutex, OnceLock};

use backlot_menu::{MenuError, MenuHost, MenuItem, MenuTab, MenuValue};

pub const BACKLOT_MENU_ABI_MAJOR: u32 = 0;
pub const BACKLOT_MENU_ABI_MINOR: u32 = 2;

pub const BACKLOT_MENU_OK: u32 = 0;
pub const BACKLOT_MENU_ERR_INVALID_ARG: u32 = 1;
pub const BACKLOT_MENU_ERR_INVALID_UTF8: u32 = 2;
pub const BACKLOT_MENU_ERR_CAPACITY: u32 = 3;
pub const BACKLOT_MENU_ERR_INTERNAL: u32 = 4;
pub const BACKLOT_MENU_ERR_EMPTY: u32 = 5;

const MAX_MENU_TEXT_BYTES: usize = 256;

static MENU_HOST: OnceLock<Mutex<MenuHost>> = OnceLock::new();

fn with_host<R>(f: impl FnOnce(&mut MenuHost) -> R) -> R {
    let lock = MENU_HOST.get_or_init(|| Mutex::new(MenuHost::new()));
    let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut guard)
}

fn map_menu_err(err: MenuError) -> u32 {
    match err {
        MenuError::CapacityExceeded => BACKLOT_MENU_ERR_CAPACITY,
        MenuError::InvalidId
        | MenuError::NotFound
        | MenuError::InvalidKind
        | MenuError::InvalidChoiceIndex => BACKLOT_MENU_ERR_INVALID_ARG,
    }
}

/// # Safety
/// If `len > 0` and `ptr` is non-null, `ptr` must be valid for `len` readable bytes
/// for the duration of this call.
unsafe fn read_utf8_bounded(ptr: *const u8, len: usize) -> Result<String, u32> {
    if ptr.is_null() || len == 0 || len > MAX_MENU_TEXT_BYTES {
        return Err(BACKLOT_MENU_ERR_INVALID_ARG);
    }
    // SAFETY: Non-null, `len > 0 && len <= MAX_MENU_TEXT_BYTES`, caller guarantees validity.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| BACKLOT_MENU_ERR_INVALID_UTF8)
}

#[no_mangle]
pub extern "C" fn backlot_menu_api_version() -> u32 {
    (BACKLOT_MENU_ABI_MAJOR << 16) | BACKLOT_MENU_ABI_MINOR
}

/// Register or update a menu tab from C/C++.
///
/// # Safety
/// `title_utf8` must be valid for `title_len` bytes when `title_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_tab(
    owner_id: u64,
    tab_id_hash: u64,
    title_utf8: *const u8,
    title_len: usize,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Forwarded from caller contract; `read_utf8_bounded` checks null/bounds/UTF-8.
        let title = match unsafe { read_utf8_bounded(title_utf8, title_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| {
            match host.register_tab(MenuTab {
                id_hash: tab_id_hash,
                owner_id,
                title,
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Register or update a boolean toggle menu item from C/C++.
///
/// # Safety
/// `label_utf8` must be valid for `label_len` bytes when `label_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_toggle(
    owner_id: u64,
    tab_id_hash: u64,
    item_id_hash: u64,
    label_utf8: *const u8,
    label_len: usize,
    default_val: u32,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 || item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Forwarded from caller contract; `read_utf8_bounded` checks null/bounds/UTF-8.
        let label = match unsafe { read_utf8_bounded(label_utf8, label_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| {
            match host.register_item(MenuItem {
                id_hash: item_id_hash,
                tab_id_hash,
                owner_id,
                label,
                value: MenuValue::Toggle(default_val != 0),
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Register or update a float slider menu item from C/C++.
///
/// # Safety
/// `label_utf8` must be valid for `label_len` bytes when `label_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_slider(
    owner_id: u64,
    tab_id_hash: u64,
    item_id_hash: u64,
    label_utf8: *const u8,
    label_len: usize,
    default_val: f32,
    min_val: f32,
    max_val: f32,
    step_val: f32,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 || item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Forwarded from caller contract; `read_utf8_bounded` checks null/bounds/UTF-8.
        let label = match unsafe { read_utf8_bounded(label_utf8, label_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| {
            match host.register_item(MenuItem {
                id_hash: item_id_hash,
                tab_id_hash,
                owner_id,
                label,
                value: MenuValue::Slider {
                    value: default_val,
                    min: min_val,
                    max: max_val,
                    step: step_val,
                },
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Register or update an action button menu item from C/C++.
///
/// # Safety
/// `label_utf8` must be valid for `label_len` bytes when `label_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_action(
    owner_id: u64,
    tab_id_hash: u64,
    item_id_hash: u64,
    label_utf8: *const u8,
    label_len: usize,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 || item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Forwarded from caller contract; `read_utf8_bounded` checks null/bounds/UTF-8.
        let label = match unsafe { read_utf8_bounded(label_utf8, label_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| {
            match host.register_item(MenuItem {
                id_hash: item_id_hash,
                tab_id_hash,
                owner_id,
                label,
                value: MenuValue::Action,
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_clear_owner(owner_id: u64) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| host.clear_owner(owner_id));
        BACKLOT_MENU_OK
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_is_open() -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        with_host(|host| u32::from(host.is_open()))
    }))
    .unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn backlot_menu_set_open(open: u32) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        with_host(|host| host.set_open(open != 0));
    }));
}

#[no_mangle]
pub extern "C" fn backlot_menu_tab_count() -> usize {
    catch_unwind(AssertUnwindSafe(|| with_host(|host| host.tab_count()))).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn backlot_menu_item_count() -> usize {
    catch_unwind(AssertUnwindSafe(|| with_host(|host| host.item_count()))).unwrap_or(0)
}

/// Read the current boolean toggle state for `item_id_hash`.
///
/// # Safety
/// `out_val` must be non-null and writable for `u32`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_get_toggle(item_id_hash: u64, out_val: *mut u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 || out_val.is_null() {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.get_toggle(item_id_hash) {
            Some(v) => {
                // SAFETY: `out_val` validated non-null by guard above.
                unsafe { *out_val = u32::from(v) };
                BACKLOT_MENU_OK
            }
            None => BACKLOT_MENU_ERR_INVALID_ARG,
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Read the current float slider value for `item_id_hash`.
///
/// # Safety
/// `out_val` must be non-null and writable for `f32`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_get_slider(item_id_hash: u64, out_val: *mut f32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 || out_val.is_null() {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.get_slider(item_id_hash) {
            Some(v) => {
                // SAFETY: `out_val` validated non-null by guard above.
                unsafe { *out_val = v };
                BACKLOT_MENU_OK
            }
            None => BACKLOT_MENU_ERR_INVALID_ARG,
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Read the current 0-based choice index for `item_id_hash`.
///
/// # Safety
/// `out_index` must be non-null and writable for `u32`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_get_choice(item_id_hash: u64, out_index: *mut u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 || out_index.is_null() {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.get_choice(item_id_hash) {
            Some(idx) => {
                // SAFETY: `out_index` validated non-null by guard above.
                unsafe { *out_index = idx as u32 };
                BACKLOT_MENU_OK
            }
            None => BACKLOT_MENU_ERR_INVALID_ARG,
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_set_toggle(item_id_hash: u64, value: u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.set_toggle(item_id_hash, value != 0) {
            Ok(()) => BACKLOT_MENU_OK,
            Err(e) => map_menu_err(e),
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_set_slider(item_id_hash: u64, value: f32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.set_slider(item_id_hash, value) {
            Ok(()) => BACKLOT_MENU_OK,
            Err(e) => map_menu_err(e),
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Pop one queued menu action event into caller-provided `out_*` pointers (`BACKLOT_MENU_ERR_EMPTY` if empty).
///
/// # Safety
/// All three `out_*` pointers must be non-null and writable for `u64`.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_drain_action(
    out_tab_hash: *mut u64,
    out_item_hash: *mut u64,
    out_owner_id: *mut u64,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if out_tab_hash.is_null() || out_item_hash.is_null() || out_owner_id.is_null() {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.pop_action() {
            Some(first) => {
                // SAFETY: Non-null validated above.
                unsafe {
                    *out_tab_hash = first.tab_id_hash;
                    *out_item_hash = first.item_id_hash;
                    *out_owner_id = first.owner_id;
                }
                BACKLOT_MENU_OK
            }
            None => BACKLOT_MENU_ERR_EMPTY,
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Register or update a multi-choice menu item (`options_joined_utf8` split by `separator`).
///
/// # Safety
/// `label_utf8` and `options_joined_utf8` must be valid for their declared byte lengths.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_choice(
    owner_id: u64,
    tab_id_hash: u64,
    item_id_hash: u64,
    label_utf8: *const u8,
    label_len: usize,
    default_index: u32,
    options_joined_utf8: *const u8,
    options_joined_len: usize,
    separator: u8,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 || item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Forwarded from caller contract; `read_utf8_bounded` checks null/bounds/UTF-8.
        let label = match unsafe { read_utf8_bounded(label_utf8, label_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        if options_joined_utf8.is_null() || options_joined_len == 0 || options_joined_len > 2048 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Validated non-null and bounded above.
        let raw_opts = unsafe { std::slice::from_raw_parts(options_joined_utf8, options_joined_len) };
        let Ok(joined) = std::str::from_utf8(raw_opts) else {
            return BACKLOT_MENU_ERR_INVALID_UTF8;
        };
        let sep_ch = if separator == 0 { '|' } else { separator as char };
        let options: Vec<String> = joined
            .split(sep_ch)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if options.is_empty() {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| {
            match host.register_item(MenuItem {
                id_hash: item_id_hash,
                tab_id_hash,
                owner_id,
                label,
                value: MenuValue::Choice {
                    selected: (default_index as usize).min(options.len() - 1),
                    options,
                },
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Register or update a read-only info row (`value_utf8` may be up to `MAX_MENU_TEXT_BYTES` bytes).
///
/// # Safety
/// `label_utf8` and `value_utf8` must be valid for their declared byte lengths.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_register_readonly(
    owner_id: u64,
    tab_id_hash: u64,
    item_id_hash: u64,
    label_utf8: *const u8,
    label_len: usize,
    value_utf8: *const u8,
    value_len: usize,
    priority: i32,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if owner_id == 0 || tab_id_hash == 0 || item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Validated inside `read_utf8_bounded`.
        let label = match unsafe { read_utf8_bounded(label_utf8, label_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        // SAFETY: Validated inside `read_utf8_bounded`.
        let text = match unsafe { read_utf8_bounded(value_utf8, value_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| {
            match host.register_item(MenuItem {
                id_hash: item_id_hash,
                tab_id_hash,
                owner_id,
                label,
                value: MenuValue::ReadOnly(text),
                priority,
            }) {
                Ok(()) => BACKLOT_MENU_OK,
                Err(e) => map_menu_err(e),
            }
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_set_choice(item_id_hash: u64, index: u32) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.set_choice(item_id_hash, index as usize) {
            Ok(()) => BACKLOT_MENU_OK,
            Err(e) => map_menu_err(e),
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

/// Update an existing read-only row's display value.
///
/// # Safety
/// `value_utf8` must be valid for `value_len` bytes when non-empty.
#[no_mangle]
pub unsafe extern "C" fn backlot_menu_set_readonly(
    item_id_hash: u64,
    value_utf8: *const u8,
    value_len: usize,
) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        // SAFETY: Validated inside `read_utf8_bounded`.
        let text = match unsafe { read_utf8_bounded(value_utf8, value_len) } {
            Ok(s) => s,
            Err(code) => return code,
        };
        with_host(|host| match host.set_readonly(item_id_hash, text) {
            Ok(()) => BACKLOT_MENU_OK,
            Err(e) => map_menu_err(e),
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[no_mangle]
pub extern "C" fn backlot_menu_activate_item(item_id_hash: u64) -> u32 {
    catch_unwind(AssertUnwindSafe(|| {
        if item_id_hash == 0 {
            return BACKLOT_MENU_ERR_INVALID_ARG;
        }
        with_host(|host| match host.activate_item(item_id_hash) {
            Ok(()) => BACKLOT_MENU_OK,
            Err(e) => map_menu_err(e),
        })
    }))
    .unwrap_or(BACKLOT_MENU_ERR_INTERNAL)
}

#[cfg(target_os = "windows")]
mod win32_entry {
    use core::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn DisableThreadLibraryCalls(hinst_dll: *mut c_void) -> i32;
    }

    const DLL_PROCESS_ATTACH: u32 = 1;

    /// Loader-lock-safe Windows DLL entry point: performs zero heap allocations and
    /// acquires no mutexes.
    ///
    /// # Safety
    /// Must only be invoked by the Windows loader according to the `DllMain` ABI contract.
    #[no_mangle]
    #[allow(non_snake_case)]
    pub unsafe extern "system" fn DllMain(
        hinst_dll: *mut c_void,
        fdw_reason: u32,
        _lpv_reserved: *mut c_void,
    ) -> i32 {
        if fdw_reason == DLL_PROCESS_ATTACH {
            // SAFETY: `hinst_dll` is the module handle provided by the Windows loader.
            let _ = unsafe { DisableThreadLibraryCalls(hinst_dll) };
        }
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static MENU_TEST_LOCK: Mutex<()> = Mutex::new(());

    fn drain_all_test_actions() {
        let (mut t, mut i, mut o) = (0u64, 0u64, 0u64);
        unsafe {
            while backlot_menu_drain_action(&mut t, &mut i, &mut o) == BACKLOT_MENU_OK {}
        }
    }

    #[test]
    fn api_version_matches_header_constants() {
        assert_eq!(backlot_menu_api_version(), 2);
    }

    #[test]
    fn c_abi_round_trip_and_owner_cleanup() {
        let _guard = MENU_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drain_all_test_actions();
        let owner_a = 0xA001_u64;
        let owner_b = 0xB002_u64;
        backlot_menu_clear_owner(owner_a);
        backlot_menu_clear_owner(owner_b);

        let tab_title = b"Sample Mod";
        let toggle_lbl = b"Enable Feature";
        let slider_lbl = b"Intensity";
        let action_lbl = b"Reset";

        unsafe {
            assert_eq!(
                backlot_menu_register_tab(owner_a, 1001, tab_title.as_ptr(), tab_title.len(), 10),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_register_toggle(
                    owner_a,
                    1001,
                    2001,
                    toggle_lbl.as_ptr(),
                    toggle_lbl.len(),
                    1,
                    20
                ),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_register_slider(
                    owner_a,
                    1001,
                    2002,
                    slider_lbl.as_ptr(),
                    slider_lbl.len(),
                    0.5,
                    0.0,
                    1.0,
                    0.1,
                    10
                ),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_register_action(
                    owner_b,
                    1002,
                    2003,
                    action_lbl.as_ptr(),
                    action_lbl.len(),
                    5
                ),
                BACKLOT_MENU_OK
            );
        }

        assert!(backlot_menu_tab_count() >= 1);
        assert!(backlot_menu_item_count() >= 3);

        unsafe {
            let mut toggle_val = 99u32;
            assert_eq!(backlot_menu_get_toggle(2001, &mut toggle_val), BACKLOT_MENU_OK);
            assert_eq!(toggle_val, 1);

            let mut slider_val = 0.0f32;
            assert_eq!(backlot_menu_get_slider(2002, &mut slider_val), BACKLOT_MENU_OK);
            assert!((slider_val - 0.5).abs() < 1e-5);

            assert_eq!(backlot_menu_set_toggle(2001, 0), BACKLOT_MENU_OK);
            assert_eq!(backlot_menu_set_slider(2002, 0.8), BACKLOT_MENU_OK);
            assert_eq!(backlot_menu_get_toggle(2001, &mut toggle_val), BACKLOT_MENU_OK);
            assert_eq!(toggle_val, 0);
            assert_eq!(backlot_menu_get_slider(2002, &mut slider_val), BACKLOT_MENU_OK);
            assert!((slider_val - 0.8).abs() < 1e-5);

            let (mut tab_h, mut item_h, mut owner_h) = (0u64, 0u64, 0u64);
            assert_eq!(
                backlot_menu_drain_action(&mut tab_h, &mut item_h, &mut owner_h),
                BACKLOT_MENU_OK
            );
            assert_eq!((tab_h, item_h, owner_h), (1001, 2001, owner_a));
            assert_eq!(
                backlot_menu_drain_action(&mut tab_h, &mut item_h, &mut owner_h),
                BACKLOT_MENU_OK
            );
            assert_eq!((tab_h, item_h, owner_h), (1001, 2002, owner_a));
            assert_eq!(
                backlot_menu_drain_action(&mut tab_h, &mut item_h, &mut owner_h),
                BACKLOT_MENU_ERR_EMPTY
            );
        }

        backlot_menu_set_open(1);
        assert_eq!(backlot_menu_is_open(), 1);
        backlot_menu_set_open(0);
        assert_eq!(backlot_menu_is_open(), 0);

        assert_eq!(backlot_menu_clear_owner(owner_a), BACKLOT_MENU_OK);
        assert_eq!(backlot_menu_clear_owner(owner_b), BACKLOT_MENU_OK);
    }

    #[test]
    fn invalid_inputs_are_rejected_safely() {
        let valid = b"Valid";
        let bad_utf8 = [0xFF_u8, 0xFE_u8];
        let oversized = [b'a'; MAX_MENU_TEXT_BYTES + 1];

        unsafe {
            assert_eq!(
                backlot_menu_register_tab(1, 10, std::ptr::null(), 5, 0),
                BACKLOT_MENU_ERR_INVALID_ARG
            );
            assert_eq!(
                backlot_menu_register_tab(1, 10, valid.as_ptr(), 0, 0),
                BACKLOT_MENU_ERR_INVALID_ARG
            );
            assert_eq!(
                backlot_menu_register_tab(0, 10, valid.as_ptr(), valid.len(), 0),
                BACKLOT_MENU_ERR_INVALID_ARG
            );
            assert_eq!(
                backlot_menu_register_tab(1, 0, valid.as_ptr(), valid.len(), 0),
                BACKLOT_MENU_ERR_INVALID_ARG
            );
            assert_eq!(
                backlot_menu_register_tab(1, 10, bad_utf8.as_ptr(), bad_utf8.len(), 0),
                BACKLOT_MENU_ERR_INVALID_UTF8
            );
            assert_eq!(
                backlot_menu_register_tab(1, 10, oversized.as_ptr(), oversized.len(), 0),
                BACKLOT_MENU_ERR_INVALID_ARG
            );
        }
        assert_eq!(backlot_menu_clear_owner(0), BACKLOT_MENU_ERR_INVALID_ARG);
    }

    #[test]
    fn v02_choice_readonly_and_activate_work() {
        let _guard = MENU_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        drain_all_test_actions();
        let owner = 0xC003_u64;
        backlot_menu_clear_owner(owner);
        unsafe {
            assert_eq!(
                backlot_menu_register_tab(owner, 3001, b"V02 Tab".as_ptr(), 7, 10),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_register_choice(
                    owner,
                    3001,
                    4001,
                    b"Mode".as_ptr(),
                    4,
                    1,
                    b"Low|Med|High".as_ptr(),
                    b"Low|Med|High".len(),
                    b'|',
                    10
                ),
                BACKLOT_MENU_OK
            );
            let mut idx = 0u32;
            assert_eq!(backlot_menu_get_choice(4001, &mut idx), BACKLOT_MENU_OK);
            assert_eq!(idx, 1);
            assert_eq!(backlot_menu_set_choice(4001, 2), BACKLOT_MENU_OK);
            assert_eq!(backlot_menu_get_choice(4001, &mut idx), BACKLOT_MENU_OK);
            assert_eq!(idx, 2);

            assert_eq!(
                backlot_menu_register_readonly(
                    owner,
                    3001,
                    4002,
                    b"Status".as_ptr(),
                    6,
                    b"Ready".as_ptr(),
                    5,
                    5
                ),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_set_readonly(4002, b"Active".as_ptr(), 6),
                BACKLOT_MENU_OK
            );
            assert_eq!(
                backlot_menu_register_action(owner, 3001, 4003, b"Trigger".as_ptr(), 7, 1),
                BACKLOT_MENU_OK
            );
            assert_eq!(backlot_menu_activate_item(4003), BACKLOT_MENU_OK);
        }
        drain_all_test_actions();
        backlot_menu_clear_owner(owner);
    }
}
