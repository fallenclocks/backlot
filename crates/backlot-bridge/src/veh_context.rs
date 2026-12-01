//! Lock-free, zero-allocation active-plugin breadcrumb tracking for crash/VEH attribution.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

/// Maximum number of `(plugin_id_hash -> plugin_id)` mappings cached for crash attribution.
pub const MAX_VEH_PLUGIN_NAMES: usize = 512;

static ACTIVE_VEH_PLUGIN_HASH: AtomicU64 = AtomicU64::new(0);
static VEH_PLUGIN_NAMES: OnceLock<RwLock<HashMap<u64, String>>> = OnceLock::new();

thread_local! {
    static THREAD_ACTIVE_VEH_PLUGIN_HASH: Cell<u64> = const { Cell::new(0) };
}

fn plugin_name_table() -> &'static RwLock<HashMap<u64, String>> {
    VEH_PLUGIN_NAMES.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Register a `(plugin_id_hash -> plugin_id)` mapping for human-readable VEH crash attribution.
///
/// Ignores `plugin_id_hash == 0` or empty IDs, and stops inserting new keys once
/// [`MAX_VEH_PLUGIN_NAMES`] entries are recorded (existing hashes can still be updated).
pub fn register_veh_plugin_name(plugin_id_hash: u64, plugin_id: &str) {
    if plugin_id_hash == 0 || plugin_id.is_empty() {
        return;
    }
    let table = plugin_name_table();
    let mut guard = table.write().unwrap_or_else(|p| p.into_inner());
    if guard.len() < MAX_VEH_PLUGIN_NAMES || guard.contains_key(&plugin_id_hash) {
        guard.insert(plugin_id_hash, plugin_id.to_string());
    }
}

/// Resolve a `plugin_id_hash` to its registered plugin ID without blocking inside VEH handlers.
///
/// Returns `None` when `plugin_id_hash == 0`. Uses `try_read()` so an exception occurring while
/// the table write lock is held never deadlocks; unregistered or contended hashes format as
/// `plugin:0x<hex>`.
pub fn resolve_veh_plugin_name(plugin_id_hash: u64) -> Option<String> {
    if plugin_id_hash == 0 {
        return None;
    }
    if let Some(table) = VEH_PLUGIN_NAMES.get() {
        if let Ok(guard) = table.try_read() {
            if let Some(name) = guard.get(&plugin_id_hash) {
                return Some(name.clone());
            }
        }
    }
    Some(format!("plugin:0x{plugin_id_hash:016x}"))
}

/// RAII scope guard that restores both thread-local and process-wide VEH plugin hashes on drop.
#[derive(Debug)]
pub struct ActivePluginBreadcrumbGuard {
    prev_thread: u64,
    prev_global: u64,
}

impl Drop for ActivePluginBreadcrumbGuard {
    fn drop(&mut self) {
        let _ = THREAD_ACTIVE_VEH_PLUGIN_HASH.try_with(|cell| cell.set(self.prev_thread));
        ACTIVE_VEH_PLUGIN_HASH.store(self.prev_global, Ordering::Release);
    }
}

/// Enter a zero-allocation active-plugin VEH scope, returning a guard that restores prior state.
pub fn enter_plugin_veh_scope(plugin_id_hash: u64) -> ActivePluginBreadcrumbGuard {
    let prev_thread = THREAD_ACTIVE_VEH_PLUGIN_HASH
        .try_with(|cell| cell.replace(plugin_id_hash))
        .unwrap_or(0);
    let prev_global = ACTIVE_VEH_PLUGIN_HASH.swap(plugin_id_hash, Ordering::AcqRel);
    ActivePluginBreadcrumbGuard {
        prev_thread,
        prev_global,
    }
}

/// Return the currently executing plugin hash for the calling thread without global fallback.
pub fn thread_active_veh_plugin_hash() -> u64 {
    THREAD_ACTIVE_VEH_PLUGIN_HASH
        .try_with(|cell| cell.get())
        .unwrap_or(0)
}

/// Return the active plugin hash (checking thread-local storage first, then global fallback).
pub fn active_veh_plugin_hash() -> u64 {
    let tls = thread_active_veh_plugin_hash();
    if tls != 0 {
        tls
    } else {
        ACTIVE_VEH_PLUGIN_HASH.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn nested_veh_scopes_restore_previous_hash_on_drop() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(thread_active_veh_plugin_hash(), 0);
        {
            let _outer = enter_plugin_veh_scope(0x1111_2222);
            assert_eq!(thread_active_veh_plugin_hash(), 0x1111_2222);
            assert_eq!(active_veh_plugin_hash(), 0x1111_2222);
            {
                let _inner = enter_plugin_veh_scope(0x3333_4444);
                assert_eq!(thread_active_veh_plugin_hash(), 0x3333_4444);
                assert_eq!(active_veh_plugin_hash(), 0x3333_4444);
            }
            assert_eq!(thread_active_veh_plugin_hash(), 0x1111_2222);
            assert_eq!(active_veh_plugin_hash(), 0x1111_2222);
        }
        assert_eq!(thread_active_veh_plugin_hash(), 0);
        assert_eq!(ACTIVE_VEH_PLUGIN_HASH.load(Ordering::Acquire), 0);
    }

    #[test]
    fn plugin_name_registration_and_unknown_fallback() {
        let _lock = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(resolve_veh_plugin_name(0), None);
        let h = 0xDEAD_BEEF_CAFE_0001u64;
        assert_eq!(
            resolve_veh_plugin_name(h).as_deref(),
            Some("plugin:0xdeadbeefcafe0001")
        );
        register_veh_plugin_name(h, "acme.test-mod");
        assert_eq!(
            resolve_veh_plugin_name(h).as_deref(),
            Some("acme.test-mod")
        );
    }
}
