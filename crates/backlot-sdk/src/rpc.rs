use std::{
    collections::BTreeMap,
    fmt,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{Arc, Mutex},
};

use crate::abi::SdkStatus;

pub const MAX_RPC_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_RPC_DEPTH: usize = 8;

/// Thread-safe synchronous inter-plugin RPC callback.
pub type RpcHandler = Arc<dyn Fn(&str) -> Result<String, SdkStatus> + Send + Sync>;

#[derive(Default)]
struct RpcInner {
    handlers: BTreeMap<(u64, u64), RpcHandler>,
    active_plugins: Vec<u64>,
}

/// Host-mediated, hash-dispatched synchronous inter-plugin RPC registry.
///
/// Plugins export handlers keyed by `(plugin_id_hash, fn_hash)` and invoke each
/// other strictly through the host—never retaining raw foreign DLL pointers across
/// hot-reloads. Re-entrant or cyclic calls (`A -> B -> A`) fail deterministically with
/// [`SdkStatus::Busy`].
#[derive(Default)]
pub struct RpcRegistry {
    inner: Mutex<RpcInner>,
}

impl fmt::Debug for RpcRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.inner.lock().map(|g| g.handlers.len()).unwrap_or(0);
        f.debug_struct("RpcRegistry")
            .field("export_count", &count)
            .finish_non_exhaustive()
    }
}

/// RAII guard marking `plugin_hash` as currently active on the script fiber so
/// cyclic RPC calls back into an already-executing plugin return [`SdkStatus::Busy`].
#[derive(Debug)]
pub struct RpcCallGuard<'a> {
    registry: &'a RpcRegistry,
    plugin_hash: u64,
    active: bool,
}

impl Drop for RpcCallGuard<'_> {
    fn drop(&mut self) {
        if !self.active || self.plugin_hash == 0 {
            return;
        }
        let mut guard = self
            .registry
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pos) = guard
            .active_plugins
            .iter()
            .rposition(|&p| p == self.plugin_hash)
        {
            guard.active_plugins.remove(pos);
        }
    }
}

impl RpcRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn export(&self, plugin_hash: u64, fn_hash: u64, handler: RpcHandler) -> SdkStatus {
        if plugin_hash == 0 || fn_hash == 0 {
            return SdkStatus::InvalidHandle;
        }
        let Ok(mut guard) = self.inner.lock() else {
            return SdkStatus::InternalError;
        };
        guard.handlers.insert((plugin_hash, fn_hash), handler);
        SdkStatus::Ok
    }

    pub fn has_export(&self, plugin_hash: u64, fn_hash: u64) -> bool {
        if plugin_hash == 0 || fn_hash == 0 {
            return false;
        }
        self.inner
            .lock()
            .is_ok_and(|g| g.handlers.contains_key(&(plugin_hash, fn_hash)))
    }

    pub fn clear_owner(&self, plugin_hash: u64) -> usize {
        if plugin_hash == 0 {
            return 0;
        }
        let Ok(mut guard) = self.inner.lock() else {
            return 0;
        };
        let before = guard.handlers.len();
        guard.handlers.retain(|&(p, _), _| p != plugin_hash);
        before.saturating_sub(guard.handlers.len())
    }

    pub fn export_count(&self) -> usize {
        self.inner.lock().map(|g| g.handlers.len()).unwrap_or(0)
    }

    /// Mark `plugin_hash` as active for the lifetime of the returned guard.
    pub fn enter_plugin(&self, plugin_hash: u64) -> RpcCallGuard<'_> {
        if plugin_hash == 0 {
            return RpcCallGuard {
                registry: self,
                plugin_hash: 0,
                active: false,
            };
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.active_plugins.push(plugin_hash);
        RpcCallGuard {
            registry: self,
            plugin_hash,
            active: true,
        }
    }

    /// Synchronously call `fn_hash` exported by `plugin_hash` with a UTF-8 `payload`.
    pub fn call_export(
        &self,
        plugin_hash: u64,
        fn_hash: u64,
        payload: &str,
    ) -> Result<String, SdkStatus> {
        if plugin_hash == 0 || fn_hash == 0 {
            return Err(SdkStatus::InvalidHandle);
        }
        if payload.len() > MAX_RPC_PAYLOAD_BYTES {
            return Err(SdkStatus::BufferTooSmall);
        }

        let handler = {
            let mut guard = self.inner.lock().map_err(|_| SdkStatus::InternalError)?;
            if guard.active_plugins.len() >= MAX_RPC_DEPTH
                || guard.active_plugins.contains(&plugin_hash)
            {
                return Err(SdkStatus::Busy);
            }
            let Some(cb) = guard.handlers.get(&(plugin_hash, fn_hash)).cloned() else {
                return Err(SdkStatus::NotFound);
            };
            guard.active_plugins.push(plugin_hash);
            cb
        };

        let _pop_guard = RpcCallGuard {
            registry: self,
            plugin_hash,
            active: true,
        };

        let res = match catch_unwind(AssertUnwindSafe(|| handler(payload))) {
            Ok(inner) => inner?,
            Err(_) => return Err(SdkStatus::InternalError),
        };
        if res.len() > MAX_RPC_PAYLOAD_BYTES {
            return Err(SdkStatus::BufferTooSmall);
        }
        Ok(res)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::hash_canonical_str;

    #[test]
    fn rpc_export_call_reentrancy_busy_panic_and_teardown() {
        let rpc = Arc::new(RpcRegistry::new());
        let p_a = hash_canonical_str("mod.alpha");
        let p_b = hash_canonical_str("mod.beta");
        let fn_ping = hash_canonical_str("ping");
        let fn_bounce = hash_canonical_str("bounce");
        let fn_panic = hash_canonical_str("boom");

        assert_eq!(rpc.call_export(p_a, fn_ping, "hi"), Err(SdkStatus::NotFound));
        assert!(!rpc.has_export(p_a, fn_ping));

        assert_eq!(
            rpc.export(p_a, fn_ping, Arc::new(|req| Ok(format!("pong:{req}")))),
            SdkStatus::Ok
        );
        assert!(rpc.has_export(p_a, fn_ping));
        assert_eq!(
            rpc.call_export(p_a, fn_ping, "42").as_deref(),
            Ok("pong:42")
        );

        let rpc_b = Arc::clone(&rpc);
        rpc.export(
            p_b,
            fn_bounce,
            Arc::new(move |req| rpc_b.call_export(p_a, fn_ping, req)),
        );

        // Cyclic call A -> B -> A while A is entered must return Busy cleanly.
        {
            let _in_a = rpc.enter_plugin(p_a);
            assert_eq!(rpc.call_export(p_b, fn_bounce, "x"), Err(SdkStatus::Busy));
        }
        // Outside A, B -> A succeeds.
        assert_eq!(
            rpc.call_export(p_b, fn_bounce, "ok").as_deref(),
            Ok("pong:ok")
        );

        // Panic inside an RPC handler returns InternalError and pops active stack cleanly.
        rpc.export(
            p_a,
            fn_panic,
            Arc::new(|_| -> Result<String, SdkStatus> { panic!("boom") }),
        );
        assert_eq!(
            rpc.call_export(p_a, fn_panic, ""),
            Err(SdkStatus::InternalError)
        );
        assert_eq!(
            rpc.call_export(p_a, fn_ping, "after_panic").as_deref(),
            Ok("pong:after_panic")
        );

        // Oversized payload rejected before calling handler.
        let big = "x".repeat(MAX_RPC_PAYLOAD_BYTES + 1);
        assert_eq!(
            rpc.call_export(p_a, fn_ping, &big),
            Err(SdkStatus::BufferTooSmall)
        );

        assert_eq!(rpc.clear_owner(p_a), 2);
        assert!(!rpc.has_export(p_a, fn_ping));
        assert_eq!(rpc.export_count(), 1);
    }
}
