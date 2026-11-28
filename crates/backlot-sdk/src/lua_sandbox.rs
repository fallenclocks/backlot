use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};

use backlot_bridge::hash_canonical_str;
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, VmState};
use thiserror::Error;

use crate::{
    abi::{HookEvent, HookKind, HookResult, SdkStatus},
    hooks::HookDispatchContext,
};

const MAX_STAGED_ABORTS: usize = 64;

#[derive(Debug, Error)]
pub enum LuaSandboxError {
    #[error("Lua runtime error: {0}")]
    Lua(#[from] mlua::Error),
    #[error("Lua plugin `{plugin}` exceeded instruction budget ({budget} instructions)")]
    BudgetExceeded { plugin: String, budget: u64 },
}

/// Hardened Lua 5.4 sandbox:
/// - Loads only `StdLib::ALL_SAFE` (no `io`, `os`, `package`, `debug`) and strips `require`/`load`/`pcall`/`xpcall`/regex DoS vectors
/// - Enforces strict memory limit (default 4 MiB)
/// - Enforces per-callback instruction budget via `LUA_MASKCOUNT` hook + unspoofable atomic flag
/// - Preserves full 64-bit `u64` hashes/handles across Lua 5.4 via `i64` bitcasting
/// - Commits staged actions only on clean callback success
pub struct LuaPluginSandbox {
    plugin_name: String,
    lua: Lua,
    instruction_budget: u64,
    active_tick: Arc<AtomicU64>,
    staged_aborts: Arc<Mutex<Vec<u64>>>,
}

impl std::fmt::Debug for LuaPluginSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LuaPluginSandbox")
            .field("plugin_name", &self.plugin_name)
            .field("instruction_budget", &self.instruction_budget)
            .finish()
    }
}

impl LuaPluginSandbox {
    pub fn new(
        plugin_name: impl Into<String>,
        memory_limit_bytes: usize,
        instruction_budget: u64,
    ) -> Result<Self, LuaSandboxError> {
        let plugin_name = plugin_name.into();
        let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())?;
        lua.set_memory_limit(memory_limit_bytes)?;

        // Strip remaining dynamic-load, GC, protected-call, and C-pattern DoS vectors.
        let globals = lua.globals();
        for forbidden in [
            "io",
            "os",
            "package",
            "debug",
            "require",
            "dofile",
            "loadfile",
            "load",
            "collectgarbage",
            "pcall",
            "xpcall",
        ] {
            globals.set(forbidden, mlua::Value::Nil)?;
        }

        if let Ok(str_tbl) = globals.get::<Table>("string") {
            for pat_fn in ["find", "match", "gmatch", "gsub"] {
                str_tbl.set(pat_fn, mlua::Value::Nil)?;
            }
        }

        let active_tick = Arc::new(AtomicU64::new(u64::MAX));
        let staged_aborts = Arc::new(Mutex::new(Vec::new()));

        // Expose minimal safe `host` API table with lossless 64-bit integer bitcasting.
        let host = lua.create_table()?;
        host.set(
            "intern",
            lua.create_function(|_, s: String| Ok(hash_canonical_str(&s) as i64))?,
        )?;

        let aborts_ref = Arc::clone(&staged_aborts);
        host.set(
            "queue_abort_scene",
            lua.create_function(move |_, scene_handle: i64| {
                let mut guard = aborts_ref.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_aborts lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ABORTS {
                    return Err(mlua::Error::RuntimeError(
                        "staged abort limit exceeded".into(),
                    ));
                }
                guard.push(scene_handle as u64);
                Ok(true)
            })?,
        )?;

        let tick_ref = Arc::clone(&active_tick);
        host.set(
            "verify_view_epoch",
            lua.create_function(move |_, view_tick: i64| {
                let current = tick_ref.load(Ordering::Acquire);
                if current == u64::MAX || (view_tick as u64) != current {
                    return Err(mlua::Error::RuntimeError(
                        "stale event view accessed outside its tick epoch".into(),
                    ));
                }
                Ok(true)
            })?,
        )?;

        globals.set("host", host)?;

        Ok(Self {
            plugin_name,
            lua,
            instruction_budget: instruction_budget.max(1_000),
            active_tick,
            staged_aborts,
        })
    }

    pub fn load_script(&self, source: &str) -> Result<(), LuaSandboxError> {
        self.with_instruction_budget(|| {
            self.lua
                .load(source)
                .set_mode(mlua::ChunkMode::Text)
                .set_name(&self.plugin_name)
                .exec()?;
            Ok(())
        })
    }

    /// Invoke a named Lua event callback (e.g., `on_scene_start`, `on_tick_1hz`),
    /// returning `HookResult::Handled` if the script returns `"handled"`, else `PassThrough`.
    pub fn invoke_hook(
        &self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        let fn_name = match event.kind {
            HookKind::OnSceneStart => "on_scene_start",
            HookKind::OnSceneEnd => "on_scene_end",
            HookKind::OnInputOverride => "on_input_override",
            HookKind::OnTick1Hz => "on_tick_1hz",
            HookKind::OnL2Prompt => "on_l2_prompt",
        };

        self.active_tick.store(event.tick, Ordering::Release);
        if let Ok(mut g) = self.staged_aborts.lock() {
            g.clear();
        }

        let res = self.with_instruction_budget(|| {
            let globals = self.lua.globals();
            let Ok(func) = globals.get::<Function>(fn_name) else {
                return Ok(HookResult::PassThrough);
            };
            let ev_tbl: Table = self.lua.create_table()?;
            ev_tbl.set("tick", event.tick as i64)?;
            ev_tbl.set("scene_handle", event.scene_handle as i64)?;
            ev_tbl.set("actor_handle", event.actor_handle as i64)?;
            ev_tbl.set("param_hash", event.param_hash as i64)?;

            let ret: Option<String> = func.call(ev_tbl)?;
            if ret.as_deref() == Some("handled") {
                Ok(HookResult::Handled)
            } else {
                Ok(HookResult::PassThrough)
            }
        });

        // Invalidate epoch after callback completes so stashed views cannot be reused.
        self.active_tick.store(u64::MAX, Ordering::Release);

        match res {
            Ok(hook_res) => {
                // Only commit staged actions when the callback completed without error/budget trip.
                if let Ok(mut g) = self.staged_aborts.lock() {
                    for scene_id in g.drain(..) {
                        let _ = ctx.queue_abort_scene(scene_id);
                    }
                }
                Ok(hook_res)
            }
            Err(err) => {
                if let Ok(mut g) = self.staged_aborts.lock() {
                    g.clear();
                }
                match err {
                    LuaSandboxError::BudgetExceeded { .. } => Err(SdkStatus::BudgetExceeded),
                    LuaSandboxError::Lua(_) => Err(SdkStatus::InternalError),
                }
            }
        }
    }

    fn with_instruction_budget<T, F>(&self, f: F) -> Result<T, LuaSandboxError>
    where
        F: FnOnce() -> Result<T, mlua::Error>,
    {
        let budget = self.instruction_budget;
        let plugin = self.plugin_name.clone();
        let counter = Arc::new(AtomicU64::new(0));
        let counter_hook = Arc::clone(&counter);
        let tripped = Arc::new(AtomicBool::new(false));
        let tripped_hook = Arc::clone(&tripped);

        self.lua.set_hook(
            HookTriggers::new().every_nth_instruction(1_000),
            move |_lua, _debug| {
                let steps = counter_hook.fetch_add(1_000, Ordering::Relaxed) + 1_000;
                if steps >= budget {
                    tripped_hook.store(true, Ordering::Release);
                    Err(mlua::Error::RuntimeError("LUA_BUDGET_EXCEEDED".into()))
                } else {
                    Ok(VmState::Continue)
                }
            },
        );

        let result = f();
        self.lua.remove_hook();

        if tripped.load(Ordering::Acquire) {
            return Err(LuaSandboxError::BudgetExceeded { plugin, budget });
        }

        match result {
            Ok(val) => Ok(val),
            Err(e) => Err(LuaSandboxError::Lua(e)),
        }
    }
}
