use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use backlot_bridge::hash_canonical_str;
use backlot_menu::{MenuHost, MenuItem, MenuTab, MenuValue, MAX_MENU_ITEMS, MAX_MENU_TABS};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, UserDataFields,
    VmState,
};
use thiserror::Error;

use crate::{
    abi::{HookEvent, HookKind, HookResult, SdkStatus},
    hooks::{DeferredPluginAction, HookDispatchContext, HookQueryState, MAX_TRIGGER_SCENE_ACTORS},
    ui::{
        HudMeterEntry, InteractionPrompt, RadialMenuEntry, UiRegistry, MAX_HUD_METERS,
        MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
    },
};

pub const DEFAULT_LUA_MEMORY_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_LUA_INSTRUCTION_BUDGET: u64 = 50_000;
pub const MAX_INTERN_KEY_LEN: usize = 1024;
pub const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;

const MAX_STAGED_ACTIONS: usize = 64;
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

fn read_bounded_import_file(plugin_dir: &Path, rel_path: &str) -> mlua::Result<(PathBuf, String)> {
    if rel_path.is_empty() || rel_path.contains('\0') {
        return Err(mlua::Error::RuntimeError(
            "host.import path must be non-empty and valid".into(),
        ));
    }
    let candidate_rel = Path::new(rel_path);
    if candidate_rel.is_absolute() {
        return Err(mlua::Error::RuntimeError(
            "host.import does not allow absolute paths".into(),
        ));
    }
    for comp in candidate_rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(mlua::Error::RuntimeError(
                    "host.import path traversal is disallowed".into(),
                ));
            }
        }
    }

    let canonical_root = fs::canonicalize(plugin_dir).map_err(|e| {
        mlua::Error::RuntimeError(format!("failed to resolve plugin_dir: {e}"))
    })?;
    let joined = canonical_root.join(candidate_rel);
    let canonical_target = fs::canonicalize(&joined).map_err(|e| {
        mlua::Error::RuntimeError(format!("host.import failed to resolve `{rel_path}`: {e}"))
    })?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(mlua::Error::RuntimeError(
            "host.import target escapes plugin_dir".into(),
        ));
    }

    let file = fs::File::open(&canonical_target).map_err(|e| {
        mlua::Error::RuntimeError(format!("host.import failed to open `{rel_path}`: {e}"))
    })?;
    let meta = file.metadata().map_err(|e| {
        mlua::Error::RuntimeError(format!("host.import failed to stat `{rel_path}`: {e}"))
    })?;
    if meta.len() > MAX_IMPORT_BYTES as u64 {
        return Err(mlua::Error::RuntimeError(format!(
            "host.import file exceeds MAX_IMPORT_BYTES ({MAX_IMPORT_BYTES} bytes)"
        )));
    }
    let mut buf = Vec::new();
    file.take((MAX_IMPORT_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| {
            mlua::Error::RuntimeError(format!("host.import failed to read `{rel_path}`: {e}"))
        })?;
    if buf.len() > MAX_IMPORT_BYTES {
        return Err(mlua::Error::RuntimeError(format!(
            "host.import file exceeds MAX_IMPORT_BYTES ({MAX_IMPORT_BYTES} bytes)"
        )));
    }
    let src = String::from_utf8(buf).map_err(|e| {
        mlua::Error::RuntimeError(format!("host.import file is not valid UTF-8: {e}"))
    })?;
    Ok((canonical_target, src))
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
/// - Commits staged actions, declarative UI, and menu entries only on clean script load or callback success
pub struct LuaPluginSandbox {
    plugin_name: String,
    plugin_id_hash: u64,
    lua: Lua,
    instruction_budget: u64,
    hook_counter: Arc<AtomicU64>,
    hook_budget: Arc<AtomicU64>,
    hook_tripped: Arc<AtomicBool>,
    active_tick: Arc<AtomicU64>,
    query_state: Arc<Mutex<HookQueryState>>,
    staged_aborts: Arc<Mutex<Vec<u64>>>,
    staged_triggers: Arc<Mutex<Vec<DeferredPluginAction>>>,
    staged_prompts: Arc<Mutex<Vec<InteractionPrompt>>>,
    staged_radial: Arc<Mutex<Vec<RadialMenuEntry>>>,
    staged_meters: Arc<Mutex<Vec<HudMeterEntry>>>,
    staged_menu_tabs: Arc<Mutex<Vec<MenuTab>>>,
    staged_menu_items: Arc<Mutex<Vec<MenuItem>>>,
    committed_ui: Mutex<UiRegistry>,
    committed_menu: Mutex<MenuHost>,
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
        Self::with_plugin_dir_and_config(
            plugin_name,
            memory_limit_bytes,
            instruction_budget,
            None,
            BTreeMap::new(),
        )
    }

    pub fn with_plugin_dir_and_config(
        plugin_name: impl Into<String>,
        memory_limit_bytes: usize,
        instruction_budget: u64,
        plugin_dir: Option<PathBuf>,
        config: BTreeMap<String, String>,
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
        let query_state = Arc::new(Mutex::new(HookQueryState::default()));
        let config = Arc::new(config);
        let staged_aborts = Arc::new(Mutex::new(Vec::new()));
        let staged_triggers = Arc::new(Mutex::new(Vec::new()));
        let staged_prompts = Arc::new(Mutex::new(Vec::<InteractionPrompt>::new()));
        let staged_radial = Arc::new(Mutex::new(Vec::<RadialMenuEntry>::new()));
        let staged_meters = Arc::new(Mutex::new(Vec::<HudMeterEntry>::new()));
        let staged_menu_tabs = Arc::new(Mutex::new(Vec::<MenuTab>::new()));
        let staged_menu_items = Arc::new(Mutex::new(Vec::<MenuItem>::new()));
        let active_imports = Arc::new(Mutex::new(BTreeSet::<PathBuf>::new()));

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
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError(
                        "staged abort limit exceeded".into(),
                    ));
                }
                guard.push(scene_handle as u64);
                Ok(true)
            })?,
        )?;

        let triggers_ref = Arc::clone(&staged_triggers);
        host.set(
            "queue_trigger_scene",
            lua.create_function(
                move |_, (scene_id_str, actors_val, anchor_str): (String, mlua::Value, Option<String>)| {
                    validate_key_len(&scene_id_str, "scene_id")?;
                    if scene_id_str.is_empty() {
                        return Err(mlua::Error::RuntimeError("scene_id must be non-empty".into()));
                    }
                    let mut actor_handles = Vec::new();
                    match actors_val {
                        mlua::Value::Integer(h) => {
                            if h == 0 {
                                return Err(mlua::Error::RuntimeError("actor_handle must be non-zero".into()));
                            }
                            actor_handles.push(h as u64);
                        }
                        mlua::Value::Table(tbl) => {
                            for pair in tbl.sequence_values::<i64>() {
                                let h = pair?;
                                if h == 0 {
                                    return Err(mlua::Error::RuntimeError("actor_handle must be non-zero".into()));
                                }
                                if actor_handles.len() >= MAX_TRIGGER_SCENE_ACTORS {
                                    return Err(mlua::Error::RuntimeError("too many actor handles".into()));
                                }
                                actor_handles.push(h as u64);
                            }
                        }
                        _ => {
                            return Err(mlua::Error::RuntimeError(
                                "actor_handles must be a table of handles or an integer handle".into(),
                            ));
                        }
                    }
                    if actor_handles.is_empty() {
                        return Err(mlua::Error::RuntimeError(
                            "actor_handles must be non-empty".into(),
                        ));
                    }
                    let anchor_hash = match anchor_str {
                        Some(ref s) if !s.is_empty() => {
                            validate_key_len(s, "anchor")?;
                            hash_canonical_str(s)
                        }
                        _ => 0,
                    };
                    let mut guard = triggers_ref.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged trigger limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::TriggerSceneMulti {
                        scene_hash: hash_canonical_str(&scene_id_str),
                        actor_handles,
                        anchor_hash,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cfg_ref = Arc::clone(&config);
        let qs_cfg_ref = Arc::clone(&query_state);
        host.set(
            "get_config",
            lua.create_function(move |_, key: String| {
                validate_key_len(&key, "config key")?;
                if let Some(v) = cfg_ref.get(&key) {
                    return Ok(Some(v.clone()));
                }
                let qs = qs_cfg_ref
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.config.get(&key).cloned())
            })?,
        )?;

        let qs_actor_ref = Arc::clone(&query_state);
        host.set(
            "query_actor",
            lua.create_function(move |lua, actor_handle: i64| {
                let handle = actor_handle as u64;
                if handle == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let qs = qs_actor_ref
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let Some(snap) = qs.actors.get(&handle) else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("actor_handle", snap.actor_handle as i64)?;
                tbl.set("health_norm", snap.health_norm)?;
                tbl.set("stamina_norm", snap.stamina_norm)?;
                tbl.set("in_scene", snap.in_scene != 0)?;
                tbl.set("flags", snap.flags)?;
                tbl.set("region_hash", snap.region_hash as i64)?;
                let pos = lua.create_table()?;
                pos.set("x", snap.pos_xyz[0])?;
                pos.set("y", snap.pos_xyz[1])?;
                pos.set("z", snap.pos_xyz[2])?;
                tbl.set("pos", pos)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let qs_meter_ref = Arc::clone(&query_state);
        host.set(
            "get_custom_meter",
            lua.create_function(move |_, (actor_handle, key_str): (i64, String)| {
                validate_key_len(&key_str, "meter_key")?;
                let handle = actor_handle as u64;
                if handle == 0 || key_str.is_empty() {
                    return Ok(None::<f32>);
                }
                let key_hash = hash_canonical_str(&key_str);
                let qs = qs_meter_ref
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.custom_meters.get(&(handle, key_hash)).copied())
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

        let menu_tabs_ref = Arc::clone(&staged_menu_tabs);
        host.set(
            "register_menu_tab",
            lua.create_function(move |_, (tab_id_str, title, priority): (String, String, i32)| {
                stage_upsert(
                    &menu_tabs_ref,
                    MAX_MENU_TABS,
                    &tab_id_str,
                    title,
                    |t| t.id_hash,
                    |id_hash, title| MenuTab {
                        id_hash,
                        owner_id: plugin_id_hash,
                        title,
                        priority,
                    },
                )
            })?,
        )?;

        let menu_toggle_ref = Arc::clone(&staged_menu_items);
        host.set(
            "register_menu_toggle",
            lua.create_function(
                move |_,
                      (tab_id_str, item_id_str, label, default_bool, priority): (
                    String,
                    String,
                    String,
                    bool,
                    i32,
                )| {
                    validate_key_len(&tab_id_str, "tab_id")?;
                    if tab_id_str.is_empty() {
                        return Err(mlua::Error::RuntimeError("tab_id must be non-empty".into()));
                    }
                    let tab_id_hash = hash_canonical_str(&tab_id_str);
                    stage_upsert(
                        &menu_toggle_ref,
                        MAX_MENU_ITEMS,
                        &item_id_str,
                        label,
                        |i| i.id_hash,
                        |id_hash, label| MenuItem {
                            id_hash,
                            tab_id_hash,
                            owner_id: plugin_id_hash,
                            label,
                            value: MenuValue::Toggle(default_bool),
                            priority,
                        },
                    )
                },
            )?,
        )?;

        let menu_slider_ref = Arc::clone(&staged_menu_items);
        host.set(
            "register_menu_slider",
            lua.create_function(
                move |_,
                      (tab_id_str, item_id_str, label, default_val, min_val, max_val, step_val, priority): (
                    String,
                    String,
                    String,
                    f32,
                    f32,
                    f32,
                    f32,
                    i32,
                )| {
                    validate_key_len(&tab_id_str, "tab_id")?;
                    if tab_id_str.is_empty() {
                        return Err(mlua::Error::RuntimeError("tab_id must be non-empty".into()));
                    }
                    let tab_id_hash = hash_canonical_str(&tab_id_str);
                    stage_upsert(
                        &menu_slider_ref,
                        MAX_MENU_ITEMS,
                        &item_id_str,
                        label,
                        |i| i.id_hash,
                        |id_hash, label| MenuItem {
                            id_hash,
                            tab_id_hash,
                            owner_id: plugin_id_hash,
                            label,
                            value: MenuValue::Slider {
                                value: default_val,
                                min: min_val,
                                max: max_val,
                                step: step_val,
                            },
                            priority,
                        },
                    )
                },
            )?,
        )?;

        let menu_action_ref = Arc::clone(&staged_menu_items);
        host.set(
            "register_menu_action",
            lua.create_function(
                move |_, (tab_id_str, item_id_str, label, priority): (String, String, String, i32)| {
                    validate_key_len(&tab_id_str, "tab_id")?;
                    if tab_id_str.is_empty() {
                        return Err(mlua::Error::RuntimeError("tab_id must be non-empty".into()));
                    }
                    let tab_id_hash = hash_canonical_str(&tab_id_str);
                    stage_upsert(
                        &menu_action_ref,
                        MAX_MENU_ITEMS,
                        &item_id_str,
                        label,
                        |i| i.id_hash,
                        |id_hash, label| MenuItem {
                            id_hash,
                            tab_id_hash,
                            owner_id: plugin_id_hash,
                            label,
                            value: MenuValue::Action,
                            priority,
                        },
                    )
                },
            )?,
        )?;

        let imports_ref = Arc::clone(&active_imports);
        host.set(
            "import",
            lua.create_function(move |lua, rel_path: String| {
                let Some(ref root) = plugin_dir else {
                    return Err(mlua::Error::RuntimeError(
                        "host.import is unavailable without a plugin directory".into(),
                    ));
                };
                let (canonical_target, src) = read_bounded_import_file(root, &rel_path)?;
                {
                    let mut active = imports_ref.lock().map_err(|_| {
                        mlua::Error::RuntimeError("active_imports lock poisoned".into())
                    })?;
                    if !active.insert(canonical_target.clone()) {
                        return Err(mlua::Error::RuntimeError(format!(
                            "circular host.import detected for `{rel_path}`"
                        )));
                    }
                }
                struct ImportGuard {
                    set: Arc<Mutex<BTreeSet<PathBuf>>>,
                    path: PathBuf,
                }
                impl Drop for ImportGuard {
                    fn drop(&mut self) {
                        if let Ok(mut g) = self.set.lock() {
                            g.remove(&self.path);
                        }
                    }
                }
                let _guard = ImportGuard {
                    set: Arc::clone(&imports_ref),
                    path: canonical_target,
                };
                lua.load(&src)
                    .set_mode(ChunkMode::Text)
                    .set_name(&rel_path)
                    .eval::<mlua::Value>()
            })?,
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
            query_state,
            staged_aborts,
            staged_triggers,
            staged_prompts,
            staged_radial,
            staged_meters,
            staged_menu_tabs,
            staged_menu_items,
            committed_ui: Mutex::new(UiRegistry::default()),
            committed_menu: Mutex::new(MenuHost::new()),
        })
    }

    pub fn plugin_name(&self) -> &str {
        &self.plugin_name
    }

    pub fn plugin_id_hash(&self) -> u64 {
        self.plugin_id_hash
    }

    fn clear_staged_ui_and_menu(&self) {
        if let Ok(mut g) = self.staged_prompts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_radial.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_meters.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_menu_tabs.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_menu_items.lock() {
            g.clear();
        }
    }

    fn commit_staged_ui_and_menu(&self) {
        if let Ok(mut ui) = self.committed_ui.lock() {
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
        if let Ok(mut menu) = self.committed_menu.lock() {
            if let Ok(mut g) = self.staged_menu_tabs.lock() {
                for tab in g.drain(..) {
                    let _ = menu.register_tab(tab);
                }
            }
            if let Ok(mut g) = self.staged_menu_items.lock() {
                for item in g.drain(..) {
                    let _ = menu.register_item(item);
                }
            }
        }
        self.clear_staged_ui_and_menu();
    }

    pub fn drain_ui_into(&self, target: &mut UiRegistry) {
        if let Ok(mut ui) = self.committed_ui.lock() {
            target.merge_from(std::mem::take(&mut *ui));
        }
    }

    pub fn drain_menu_into(&self, target: &mut MenuHost) {
        if let Ok(mut menu) = self.committed_menu.lock() {
            for tab in menu.tabs().iter().cloned() {
                let _ = target.register_tab(tab);
            }
            for item in menu.items().iter().cloned() {
                let _ = target.register_item(item);
            }
            *menu = MenuHost::new();
        }
    }

    pub fn load_script(&self, source: &str) -> Result<(), LuaSandboxError> {
        self.clear_staged_ui_and_menu();
        let res = self.with_instruction_budget(|| {
            self.lua
                .load(source)
                .set_mode(ChunkMode::Text)
                .set_name(&self.plugin_name)
                .exec()?;
            Ok(())
        });
        match res {
            Ok(()) => {
                self.commit_staged_ui_and_menu();
                Ok(())
            }
            Err(err) => {
                self.clear_staged_ui_and_menu();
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
            HookKind::OnPromptSelected => "on_prompt_selected",
            HookKind::OnRadialSelected => "on_radial_selected",
            HookKind::OnMenuAction => "on_menu_action",
        };

        self.active_tick.store(event.tick, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = ctx.query.clone();
        }
        if let Ok(mut g) = self.staged_aborts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_triggers.lock() {
            g.clear();
        }
        self.clear_staged_ui_and_menu();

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
                // Only commit staged actions, UI & menu when the callback completed without error/budget trip.
                if let Ok(mut g) = self.staged_aborts.lock() {
                    for scene_id in g.drain(..) {
                        let _ = ctx.queue_abort_scene(scene_id);
                    }
                }
                if let Ok(mut g) = self.staged_triggers.lock() {
                    for action in g.drain(..) {
                        if let DeferredPluginAction::TriggerSceneMulti {
                            scene_hash,
                            actor_handles,
                            anchor_hash,
                        } = action
                        {
                            let _ =
                                ctx.queue_trigger_scene_multi(scene_hash, actor_handles, anchor_hash);
                        }
                    }
                }
                self.commit_staged_ui_and_menu();
                Ok(hook_res)
            }
            Err(err) => {
                if let Ok(mut g) = self.staged_aborts.lock() {
                    g.clear();
                }
                if let Ok(mut g) = self.staged_triggers.lock() {
                    g.clear();
                }
                self.clear_staged_ui_and_menu();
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
