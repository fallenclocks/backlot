use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};

use backlot_bridge::hash_canonical_str;
use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, UserDataFields, VmState};
use thiserror::Error;

use crate::{
    abi::{HookEvent, HookKind, HookResult, SdkStatus},
    hooks::HookDispatchContext,
    ui::{
        HudMeterEntry, InteractionPrompt, RadialMenuEntry, UiRegistry, MAX_HUD_METERS,
        MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
    },
};

pub const DEFAULT_LUA_MEMORY_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_LUA_INSTRUCTION_BUDGET: u64 = 50_000;
pub const MAX_INTERN_KEY_LEN: usize = 1024;

const MAX_STAGED_ABORTS: usize = 64;
const DROP_INSTRUCTION_BUDGET: u64 = 1_000;

#[derive(Debug, Error)]
pub enum LuaSandboxError {
    #[error("Lua runtime error: {0}")]
    Lua(#[from] mlua::Error),
    #[error("Lua plugin `{plugin}` exceeded instruction budget ({budget} instructions)")]
    BudgetExceeded { plugin: String, budget: u64 },
}

fn validate_key_len(key: &str, field_name: &str) -> mlua::Result<()> {
    if key.len() > MAX_INTERN_KEY_LEN {
        return Err(mlua::Error::RuntimeError(format!(
            "{field_name} exceeds MAX_INTERN_KEY_LEN ({MAX_INTERN_KEY_LEN} bytes)"
        )));
    }
    Ok(())
}

fn hash_optional_key(s: &str) -> u64 {
    if s.is_empty() {
        0
    } else {
        hash_canonical_str(s)
    }
}

fn stage_upsert<T>(
    staged: &Arc<Mutex<Vec<T>>>,
    max_len: usize,
    id_str: &str,
    label: String,
    get_id: impl Fn(&T) -> u64,
    build: impl FnOnce(u64, String) -> T,
) -> mlua::Result<bool> {
    validate_key_len(id_str, "UI id")?;
    if id_str.is_empty() || label.is_empty() {
        return Err(mlua::Error::RuntimeError(
            "UI id and label must be non-empty".into(),
        ));
    }
    if label.len() > MAX_UI_LABEL_LEN {
        return Err(mlua::Error::RuntimeError(
            "UI label exceeds MAX_UI_LABEL_LEN".into(),
        ));
    }
    let id_hash = hash_canonical_str(id_str);
    let mut guard = staged
        .lock()
        .map_err(|_| mlua::Error::RuntimeError("staged UI lock poisoned".into()))?;
    let item = build(id_hash, label);
    if let Some(existing) = guard.iter_mut().find(|e| get_id(e) == id_hash) {
        *existing = item;
        return Ok(true);
    }
    if guard.len() >= max_len {
        return Err(mlua::Error::RuntimeError(
            "staged UI entry budget exceeded".into(),
        ));
    }
    guard.push(item);
    Ok(true)
}

/// Epoch-guarded event view passed to Lua hook callbacks. Accessing any field outside
/// the tick epoch in which the callback executes raises a Lua runtime error.
struct HookEventView {
    tick: u64,
    scene_handle: u64,
    actor_handle: u64,
    param_hash: u64,
    active_tick: Arc<AtomicU64>,
}

impl HookEventView {
    fn check_epoch(&self) -> mlua::Result<()> {
        let current = self.active_tick.load(Ordering::Acquire);
        if current == u64::MAX || current != self.tick {
            return Err(mlua::Error::RuntimeError(
                "stale event view accessed outside its tick epoch".into(),
            ));
        }
        Ok(())
    }
}

impl UserData for HookEventView {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("tick", |_, this| {
            this.check_epoch()?;
            Ok(this.tick as i64)
        });
        fields.add_field_method_get("scene_handle", |_, this| {
            this.check_epoch()?;
            Ok(this.scene_handle as i64)
        });
        fields.add_field_method_get("actor_handle", |_, this| {
            this.check_epoch()?;
            Ok(this.actor_handle as i64)
        });
        fields.add_field_method_get("param_hash", |_, this| {
            this.check_epoch()?;
            Ok(this.param_hash as i64)
        });
    }
}

/// Hardened Lua 5.4 sandbox:
/// - Loads only `TABLE | STRING | UTF8 | MATH` (no `io`, `os`, `package`, `debug`, `coroutine`) and strips `require`/`load`/`pcall`/`xpcall`/`warn`/regex DoS vectors
/// - Blocks `__gc` and `__close` metamethod registration via wrapped `setmetatable`
/// - Enforces strict memory limit (default 4 MiB)
/// - Keeps a persistent `LUA_MASKCOUNT` instruction-budget hook installed for the lifetime of the VM (including drop)
/// - Preserves full 64-bit `u64` hashes/handles across Lua 5.4 via `i64` bitcasting
/// - Enforces transient event-view epoch checks via `HookEventView` userdata
/// - Commits staged actions and declarative UI entries only on clean script load or callback success
pub struct LuaPluginSandbox {
    plugin_name: String,
    plugin_id_hash: u64,
    lua: Lua,
    instruction_budget: u64,
    hook_counter: Arc<AtomicU64>,
    hook_budget: Arc<AtomicU64>,
    hook_tripped: Arc<AtomicBool>,
    active_tick: Arc<AtomicU64>,
    staged_aborts: Arc<Mutex<Vec<u64>>>,
    staged_prompts: Arc<Mutex<Vec<InteractionPrompt>>>,
    staged_radial: Arc<Mutex<Vec<RadialMenuEntry>>>,
    staged_meters: Arc<Mutex<Vec<HudMeterEntry>>>,
    committed_ui: Mutex<UiRegistry>,
}

impl std::fmt::Debug for LuaPluginSandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LuaPluginSandbox")
            .field("plugin_name", &self.plugin_name)
            .field("plugin_id_hash", &self.plugin_id_hash)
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
        let plugin_id_hash = hash_canonical_str(&plugin_name);
        let lua = Lua::new_with(
            StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(memory_limit_bytes)?;

        // Strip remaining dynamic-load, coroutine, GC, protected-call, warn, and C-pattern DoS vectors.
        let globals = lua.globals();
        for forbidden in [
            "io",
            "os",
            "package",
            "debug",
            "coroutine",
            "require",
            "dofile",
            "loadfile",
            "load",
            "collectgarbage",
            "pcall",
            "xpcall",
            "warn",
        ] {
            globals.set(forbidden, mlua::Value::Nil)?;
        }

        // Wrap `setmetatable` so scripts cannot register `__gc` or `__close` finalizers.
        let orig_setmetatable: Function = globals.get("setmetatable")?;
        let safe_setmetatable =
            lua.create_function(move |_, (tbl, mt): (Table, mlua::Value)| {
                if let mlua::Value::Table(ref mt_tbl) = mt {
                    let has_gc = !matches!(mt_tbl.raw_get::<mlua::Value>("__gc")?, mlua::Value::Nil);
                    let has_close =
                        !matches!(mt_tbl.raw_get::<mlua::Value>("__close")?, mlua::Value::Nil);
                    if has_gc || has_close {
                        return Err(mlua::Error::RuntimeError(
                            "__gc and __close metamethods are disallowed in sandbox".into(),
                        ));
                    }
                }
                orig_setmetatable.call::<Table>((tbl, mt))
            })?;
        globals.set("setmetatable", safe_setmetatable)?;

        if let Ok(str_tbl) = globals.get::<Table>("string") {
            for pat_fn in ["find", "match", "gmatch", "gsub"] {
                str_tbl.set(pat_fn, mlua::Value::Nil)?;
            }
        }

        let active_tick = Arc::new(AtomicU64::new(u64::MAX));
        let staged_aborts = Arc::new(Mutex::new(Vec::new()));
        let staged_prompts = Arc::new(Mutex::new(Vec::<InteractionPrompt>::new()));
        let staged_radial = Arc::new(Mutex::new(Vec::<RadialMenuEntry>::new()));
        let staged_meters = Arc::new(Mutex::new(Vec::<HudMeterEntry>::new()));

        // Expose minimal safe `host` API table with lossless 64-bit integer bitcasting.
        let host = lua.create_table()?;
        host.set(
            "intern",
            lua.create_function(|_, s: String| {
                validate_key_len(&s, "intern key")?;
                Ok(hash_canonical_str(&s) as i64)
            })?,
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

        let prompts_ref = Arc::clone(&staged_prompts);
        host.set(
            "register_prompt",
            lua.create_function(
                move |_,
                      (id_str, scene_id_str, label, input_hint, priority): (
                    String,
                    String,
                    String,
                    Option<String>,
                    i32,
                )| {
                    validate_key_len(&scene_id_str, "scene_id")?;
                    let input_hint = input_hint.unwrap_or_default();
                    if input_hint.len() > MAX_UI_LABEL_LEN {
                        return Err(mlua::Error::RuntimeError(
                            "input_hint exceeds MAX_UI_LABEL_LEN".into(),
                        ));
                    }
                    stage_upsert(
                        &prompts_ref,
                        MAX_PROMPTS,
                        &id_str,
                        label,
                        |p| p.id_hash,
                        |id_hash, label| InteractionPrompt {
                            id_hash,
                            plugin_id_hash,
                            scene_hash: hash_optional_key(&scene_id_str),
                            label,
                            input_hint,
                            priority,
                        },
                    )
                },
            )?,
        )?;

        let radial_ref = Arc::clone(&staged_radial);
        host.set(
            "register_radial",
            lua.create_function(
                move |_,
                      (id_str, category_str, action_str, label, priority): (
                    String,
                    String,
                    String,
                    String,
                    i32,
                )| {
                    validate_key_len(&category_str, "category")?;
                    validate_key_len(&action_str, "action")?;
                    stage_upsert(
                        &radial_ref,
                        MAX_RADIAL_ENTRIES,
                        &id_str,
                        label,
                        |e| e.id_hash,
                        |id_hash, label| RadialMenuEntry {
                            id_hash,
                            plugin_id_hash,
                            category_hash: hash_optional_key(&category_str),
                            action_hash: hash_optional_key(&action_str),
                            label,
                            priority,
                        },
                    )
                },
            )?,
        )?;

        let meters_ref = Arc::clone(&staged_meters);
        host.set(
            "set_hud_meter",
            lua.create_function(
                move |_,
                      (id_str, meter_key_str, label, value_norm, visible): (
                    String,
                    String,
                    String,
                    f32,
                    bool,
                )| {
                    validate_key_len(&meter_key_str, "meter_key")?;
                    stage_upsert(
                        &meters_ref,
                        MAX_HUD_METERS,
                        &id_str,
                        label,
                        |m| m.id_hash,
                        |id_hash, label| HudMeterEntry {
                            id_hash,
                            plugin_id_hash,
                            meter_key_hash: hash_optional_key(&meter_key_str),
                            label,
                            value_norm,
                            visible,
                        },
                    )
                },
            )?,
        )?;

        globals.set("host", host)?;

        // Install a persistent instruction-budget hook for the entire lifetime of `lua`
        // so that even code running during VM drop (`lua_close`) cannot hang the host.
        let hook_counter = Arc::new(AtomicU64::new(0));
        let hook_budget = Arc::new(AtomicU64::new(DROP_INSTRUCTION_BUDGET));
        let hook_tripped = Arc::new(AtomicBool::new(false));
        {
            let counter = Arc::clone(&hook_counter);
            let budget = Arc::clone(&hook_budget);
            let tripped = Arc::clone(&hook_tripped);
            lua.set_hook(
                HookTriggers::new().every_nth_instruction(1_000),
                move |_lua, _debug| {
                    let steps = counter.fetch_add(1_000, Ordering::Relaxed) + 1_000;
                    if steps >= budget.load(Ordering::Acquire) {
                        tripped.store(true, Ordering::Release);
                        Err(mlua::Error::RuntimeError("LUA_BUDGET_EXCEEDED".into()))
                    } else {
                        Ok(VmState::Continue)
                    }
                },
            );
        }

        Ok(Self {
            plugin_name,
            plugin_id_hash,
            lua,
            instruction_budget: instruction_budget.max(1_000),
            hook_counter,
            hook_budget,
            hook_tripped,
            active_tick,
            staged_aborts,
            staged_prompts,
            staged_radial,
            staged_meters,
            committed_ui: Mutex::new(UiRegistry::default()),
        })
    }

    pub fn plugin_name(&self) -> &str {
        &self.plugin_name
    }

    pub fn plugin_id_hash(&self) -> u64 {
        self.plugin_id_hash
    }

    fn clear_staged_ui(&self) {
        if let Ok(mut g) = self.staged_prompts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_radial.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_meters.lock() {
            g.clear();
        }
    }

    fn commit_staged_ui(&self) {
        let Ok(mut ui) = self.committed_ui.lock() else {
            self.clear_staged_ui();
            return;
        };
        if let Ok(mut g) = self.staged_prompts.lock() {
            for prompt in g.drain(..) {
                let _ = ui.register_prompt(prompt);
            }
        }
        if let Ok(mut g) = self.staged_radial.lock() {
            for entry in g.drain(..) {
                let _ = ui.register_radial_entry(entry);
            }
        }
        if let Ok(mut g) = self.staged_meters.lock() {
            for meter in g.drain(..) {
                let _ = ui.set_hud_meter(meter);
            }
        }
    }

    pub fn drain_ui_into(&self, target: &mut UiRegistry) {
        if let Ok(mut ui) = self.committed_ui.lock() {
            target.merge_from(std::mem::take(&mut *ui));
        }
    }

    pub fn load_script(&self, source: &str) -> Result<(), LuaSandboxError> {
        self.clear_staged_ui();
        let res = self.with_instruction_budget(|| {
            self.lua
                .load(source)
                .set_mode(mlua::ChunkMode::Text)
                .set_name(&self.plugin_name)
                .exec()?;
            Ok(())
        });
        match res {
            Ok(()) => {
                self.commit_staged_ui();
                Ok(())
            }
            Err(err) => {
                self.clear_staged_ui();
                Err(err)
            }
        }
    }

    /// Invoke a named Lua event callback (e.g., `on_scene_start`, `on_tick_1hz`),
    /// returning `HookResult::Handled` if the script returns `"handled"`, else `PassThrough`.
    pub fn invoke_hook(
        &self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        let fn_name = match kind {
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
        self.clear_staged_ui();

        let res = self.with_instruction_budget(|| {
            let globals = self.lua.globals();
            let Ok(func) = globals.get::<Function>(fn_name) else {
                return Ok(HookResult::PassThrough);
            };
            let ev_view = HookEventView {
                tick: event.tick,
                scene_handle: event.scene_handle,
                actor_handle: event.actor_handle,
                param_hash: event.param_hash,
                active_tick: Arc::clone(&self.active_tick),
            };

            let ret: Option<String> = func.call(ev_view)?;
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
                // Only commit staged actions & UI when the callback completed without error/budget trip.
                if let Ok(mut g) = self.staged_aborts.lock() {
                    for scene_id in g.drain(..) {
                        let _ = ctx.queue_abort_scene(scene_id);
                    }
                }
                self.commit_staged_ui();
                Ok(hook_res)
            }
            Err(err) => {
                if let Ok(mut g) = self.staged_aborts.lock() {
                    g.clear();
                }
                self.clear_staged_ui();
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
        struct DropBudgetGuard<'a> {
            counter: &'a AtomicU64,
            budget: &'a AtomicU64,
        }
        impl Drop for DropBudgetGuard<'_> {
            fn drop(&mut self) {
                self.counter.store(0, Ordering::Release);
                self.budget
                    .store(DROP_INSTRUCTION_BUDGET, Ordering::Release);
            }
        }

        let budget = self.instruction_budget;
        let plugin = self.plugin_name.clone();
        self.hook_counter.store(0, Ordering::Release);
        self.hook_tripped.store(false, Ordering::Release);
        self.hook_budget.store(budget, Ordering::Release);

        let _reset = DropBudgetGuard {
            counter: &self.hook_counter,
            budget: &self.hook_budget,
        };

        let result = f();
        let tripped = self.hook_tripped.swap(false, Ordering::AcqRel);

        if tripped {
            return Err(LuaSandboxError::BudgetExceeded { plugin, budget });
        }

        match result {
            Ok(val) => Ok(val),
            Err(e) => Err(LuaSandboxError::Lua(e)),
        }
    }
}
