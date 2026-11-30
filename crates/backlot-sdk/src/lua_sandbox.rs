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

use backlot_bridge::{hash_canonical_str, EntityHandle};
use backlot_menu::{
    HotkeyRegistration, HotkeyRegistry, KeyChord, KeyModifiers, MenuConfigValue, MenuHost,
    MenuItem, MenuTab, MenuValue, MAX_MENU_ITEMS, MAX_MENU_TABS,
};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, StdLib, Table, UserData, UserDataFields,
    VmState,
};
use thiserror::Error;

use crate::{
    abi::{unpack_opaque_handle, HookEvent, HookKind, HookResult, SdkStatus},
    hooks::{DeferredPluginAction, HookDispatchContext, HookQueryState, MAX_TRIGGER_SCENE_ACTORS},
    ui::{
        HudMeterEntry, InteractionPrompt, PromptMode, RadialMenuEntry, UiRegistry,
        MAX_HUD_METERS, MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
    },
};

pub const DEFAULT_LUA_MEMORY_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_LUA_INSTRUCTION_BUDGET: u64 = 50_000;
/// Tighter instruction budget for Tier 2 fixed-timestep simulation hooks (`OnTickSim`, default 20 Hz).
pub const DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET: u64 = 10_000;
/// Strict instruction budget for opt-in Tier 3 per-frame hooks (`OnFrame`, 60+ Hz).
pub const DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET: u64 = 3_000;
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

fn parse_garment_slot(val: &mlua::Value) -> mlua::Result<Option<u8>> {
    match val {
        mlua::Value::Integer(n) if (0..=10).contains(n) => Ok(Some(*n as u8)),
        mlua::Value::Number(f)
            if f.is_finite() && f.fract() == 0.0 && (0.0..=10.0).contains(f) =>
        {
            Ok(Some(*f as u8))
        }
        mlua::Value::String(s) => {
            let name = s.to_str()?;
            Ok(match name.trim().to_ascii_lowercase().as_str() {
                "hat" => Some(0),
                "eyewear" => Some(1),
                "mask" => Some(2),
                "outerwear" => Some(3),
                "top" => Some(4),
                "under_top" => Some(5),
                "bottom" => Some(6),
                "under_bottom" => Some(7),
                "footwear" => Some(8),
                "gloves" => Some(9),
                "accessory" => Some(10),
                _ => None,
            })
        }
        _ => Ok(None),
    }
}

fn parse_garment_state(val: &mlua::Value) -> mlua::Result<Option<u8>> {
    match val {
        mlua::Value::Integer(n) if (0..=3).contains(n) => Ok(Some(*n as u8)),
        mlua::Value::Number(f)
            if f.is_finite() && f.fract() == 0.0 && (0.0..=3.0).contains(f) =>
        {
            Ok(Some(*f as u8))
        }
        mlua::Value::String(s) => {
            let name = s.to_str()?;
            Ok(match name.trim().to_ascii_lowercase().as_str() {
                "worn" => Some(0),
                "open" => Some(1),
                "displaced" => Some(2),
                "removed" => Some(3),
                _ => None,
            })
        }
        _ => Ok(None),
    }
}

const fn garment_state_name(state: u8) -> Option<&'static str> {
    match state {
        0 => Some("worn"),
        1 => Some("open"),
        2 => Some("displaced"),
        3 => Some("removed"),
        _ => None,
    }
}

fn hash_optional_key(s: &str) -> u64 {
    if s.is_empty() {
        0
    } else {
        hash_canonical_str(s)
    }
}

fn joaat_u32(input: &str) -> u32 {
    let mut hash: u32 = 0;
    for &b in input.as_bytes() {
        let lower = b.to_ascii_lowercase();
        hash = hash.wrapping_add(lower as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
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
    delta_sec: f32,
    delta_ms: f32,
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
        fields.add_field_method_get("delta_sec", |_, this| {
            this.check_epoch()?;
            Ok(this.delta_sec)
        });
        fields.add_field_method_get("delta_ms", |_, this| {
            this.check_epoch()?;
            Ok(this.delta_ms)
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
    allow_on_frame: bool,
    hook_counter: Arc<AtomicU64>,
    hook_budget: Arc<AtomicU64>,
    hook_tripped: Arc<AtomicBool>,
    active_tick: Arc<AtomicU64>,
    empty_query_state: Arc<HookQueryState>,
    query_state: Arc<Mutex<Arc<HookQueryState>>>,
    staged_aborts: Arc<Mutex<Vec<u64>>>,
    staged_triggers: Arc<Mutex<Vec<DeferredPluginAction>>>,
    staged_prompts: Arc<Mutex<Vec<InteractionPrompt>>>,
    staged_radial: Arc<Mutex<Vec<RadialMenuEntry>>>,
    staged_meters: Arc<Mutex<Vec<HudMeterEntry>>>,
    staged_menu_tabs: Arc<Mutex<Vec<MenuTab>>>,
    staged_menu_items: Arc<Mutex<Vec<MenuItem>>>,
    committed_ui: Mutex<UiRegistry>,
    committed_menu: Mutex<MenuHost>,
    committed_hotkeys: Mutex<HotkeyRegistry>,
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
        let empty_query_state = Arc::new(HookQueryState::default());
        let query_state = Arc::new(Mutex::new(Arc::clone(&empty_query_state)));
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
                        |id_hash, label| {
                            InteractionPrompt::simple(
                                id_hash,
                                plugin_id_hash,
                                hash_optional_key(&scene_id_str),
                                label,
                                input_hint,
                                priority,
                            )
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

        // --- Stage 10A Framework Engine APIs ---
        let qs_delta = Arc::clone(&query_state);
        host.set(
            "get_delta_sec",
            lua.create_function(move |_, ()| {
                let qs = qs_delta
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.delta_sec)
            })?,
        )?;

        let qs_player = Arc::clone(&query_state);
        host.set(
            "get_player",
            lua.create_function(move |_, ()| {
                let qs = qs_player
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                if qs.player_handle == 0 {
                    Ok(None::<i64>)
                } else {
                    Ok(Some(qs.player_handle as i64))
                }
            })?,
        )?;

        let qs_lockon = Arc::clone(&query_state);
        host.set(
            "get_lock_on_target",
            lua.create_function(move |_, ()| {
                let qs = qs_lockon
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                if qs.lock_on_target == 0 {
                    Ok(None::<i64>)
                } else {
                    Ok(Some(qs.lock_on_target as i64))
                }
            })?,
        )?;

        let qs_wanted = Arc::clone(&query_state);
        host.set(
            "get_wanted_level",
            lua.create_function(move |_, ()| {
                let qs = qs_wanted
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.wanted_level as i64)
            })?,
        )?;

        let qs_nearby = Arc::clone(&query_state);
        host.set(
            "find_nearby_actors",
            lua.create_function(move |lua, (x, y, z, radius_m): (f32, f32, f32, f32)| {
                if !x.is_finite() || !y.is_finite() || !z.is_finite() || !radius_m.is_finite() || radius_m < 0.0 {
                    return Err(mlua::Error::RuntimeError("invalid coordinates or radius".into()));
                }
                let qs = qs_nearby
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let r2 = radius_m * radius_m;
                let mut hits: Vec<(f32, &crate::abi::ActorQuerySnapshot)> = qs
                    .actors
                    .values()
                    .filter_map(|a| {
                        let dx = a.pos_xyz[0] - x;
                        let dy = a.pos_xyz[1] - y;
                        let dz = a.pos_xyz[2] - z;
                        let d2 = dx * dx + dy * dy + dz * dz;
                        if d2 <= r2 {
                            Some((d2.sqrt(), a))
                        } else {
                            None
                        }
                    })
                    .collect();
                hits.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.actor_handle.cmp(&b.1.actor_handle)));
                let out = lua.create_table()?;
                for (idx, (dist_m, snap)) in hits.into_iter().take(64).enumerate() {
                    let row = lua.create_table()?;
                    row.set("actor_handle", snap.actor_handle as i64)?;
                    row.set("dist_m", dist_m)?;
                    row.set("health_norm", snap.health_norm)?;
                    row.set("stamina_norm", snap.stamina_norm)?;
                    row.set("in_scene", snap.in_scene != 0)?;
                    row.set("flags", snap.flags)?;
                    let pos = lua.create_table()?;
                    pos.set("x", snap.pos_xyz[0])?;
                    pos.set("y", snap.pos_xyz[1])?;
                    pos.set("z", snap.pos_xyz[2])?;
                    row.set("pos", pos)?;
                    out.set(idx + 1, row)?;
                }
                Ok(out)
            })?,
        )?;

        let qs_scenes = Arc::clone(&query_state);
        host.set(
            "query_scenes",
            lua.create_function(move |lua, filter: Option<mlua::Table>| {
                let mut req_tags = Vec::new();
                let mut exc_tags = Vec::new();
                let mut min_roles: Option<usize> = None;
                let mut max_roles: Option<usize> = None;
                let mut anchor: Option<String> = None;
                if let Some(tbl) = filter {
                    if let Ok(t) = tbl.get::<mlua::Table>("tags") {
                        for v in t.sequence_values::<String>() {
                            req_tags.push(v?);
                        }
                    }
                    if let Ok(t) = tbl.get::<mlua::Table>("exclude_tags") {
                        for v in t.sequence_values::<String>() {
                            exc_tags.push(v?);
                        }
                    }
                    if let Ok(Some(v)) = tbl.get::<Option<usize>>("min_roles") {
                        min_roles = Some(v);
                    }
                    if let Ok(Some(v)) = tbl.get::<Option<usize>>("max_roles") {
                        max_roles = Some(v);
                    }
                    if let Ok(Some(v)) = tbl.get::<Option<String>>("anchor") {
                        anchor = Some(v);
                    }
                }
                let qs = qs_scenes
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let out = lua.create_table()?;
                let mut out_idx = 1usize;
                for scene in &qs.scenes {
                    if let Some(min_r) = min_roles {
                        if scene.role_count < min_r {
                            continue;
                        }
                    }
                    if let Some(max_r) = max_roles {
                        if scene.role_count > max_r {
                            continue;
                        }
                    }
                    if let Some(ref anc) = anchor {
                        if !scene.allowed_anchors.iter().any(|a| a == anc) {
                            continue;
                        }
                    }
                    if !req_tags.iter().all(|t| scene.tags.iter().any(|st| st == t)) {
                        continue;
                    }
                    if exc_tags.iter().any(|t| scene.tags.iter().any(|st| st == t)) {
                        continue;
                    }
                    let row = lua.create_table()?;
                    row.set("id", scene.full_id.clone())?;
                    row.set("hash", scene.scene_hash as i64)?;
                    row.set("pack_id", scene.pack_id.clone())?;
                    row.set("display_name", scene.display_name.clone())?;
                    row.set("role_count", scene.role_count)?;
                    let tags_tbl = lua.create_table()?;
                    for (i, t) in scene.tags.iter().enumerate() {
                        tags_tbl.set(i + 1, t.clone())?;
                    }
                    row.set("tags", tags_tbl)?;
                    let anc_tbl = lua.create_table()?;
                    for (i, a) in scene.allowed_anchors.iter().enumerate() {
                        anc_tbl.set(i + 1, a.clone())?;
                    }
                    row.set("allowed_anchors", anc_tbl)?;
                    out.set(out_idx, row)?;
                    out_idx += 1;
                }
                Ok(out)
            })?,
        )?;

        let st_intensity = Arc::clone(&staged_triggers);
        host.set(
            "set_scene_intensity",
            lua.create_function(move |_, (scene_handle, intensity): (i64, f32)| {
                if scene_handle == 0 || !intensity.is_finite() {
                    return Ok(false);
                }
                let mut guard = st_intensity
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("staged_triggers lock poisoned".into()))?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SetSceneIntensity {
                    scene_id: scene_handle as u64,
                    intensity,
                });
                Ok(true)
            })?,
        )?;

        let st_input = Arc::clone(&staged_triggers);
        host.set(
            "submit_scene_input",
            lua.create_function(move |_, (scene_handle, role, action): (i64, String, String)| {
                if scene_handle == 0 || action.is_empty() {
                    return Ok(false);
                }
                validate_key_len(&role, "role")?;
                validate_key_len(&action, "action")?;
                let mut guard = st_input
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("staged_triggers lock poisoned".into()))?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SubmitSceneInput {
                    scene_id: scene_handle as u64,
                    role,
                    action,
                });
                Ok(true)
            })?,
        )?;

        let st_jump = Arc::clone(&staged_triggers);
        host.set(
            "jump_to_node",
            lua.create_function(
                move |_, (scene_handle, node_id, opts): (i64, String, Option<mlua::Table>)| {
                    if scene_handle == 0 || node_id.is_empty() {
                        return Ok(false);
                    }
                    validate_key_len(&node_id, "node_id")?;
                    let match_mode: u8 = if let Some(tbl) = opts {
                        match tbl.get::<Option<String>>("match_mode")? {
                            None => 0,
                            Some(s) => match s.trim().to_ascii_lowercase().as_str() {
                                "none" => 0,
                                "best_pose" => 1,
                                "match_phase" => 2,
                                _ => return Ok(false),
                            },
                        }
                    } else {
                        0
                    };
                    let mut guard = st_jump.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::JumpToSceneNode {
                        scene_id: scene_handle as u64,
                        node_id,
                        match_mode,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_phase_warp = Arc::clone(&staged_triggers);
        host.set(
            "set_scene_phase_warp",
            lua.create_function(
                move |_, (scene_handle, profile_val): (i64, mlua::Value)| {
                    if scene_handle == 0 {
                        return Ok(false);
                    }
                    let profile: u8 = match profile_val {
                        mlua::Value::Integer(n) if (0..=3).contains(&n) => n as u8,
                        mlua::Value::Number(f) if f.is_finite() && f.fract() == 0.0 && (0.0..=3.0).contains(&f) => {
                            f as u8
                        }
                        mlua::Value::String(s) => {
                            let name = s.to_str()?;
                            match name.trim().to_ascii_lowercase().as_str() {
                                "linear" => 0,
                                "snap_apex" => 1,
                                "heavy_impact" => 2,
                                "beat_synced" => 3,
                                _ => return Ok(false),
                            }
                        }
                        _ => return Ok(false),
                    };
                    let mut guard = st_phase_warp.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::SetScenePhaseWarp {
                        scene: scene_handle as u64,
                        profile,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let qs_corridor = Arc::clone(&query_state);
        host.set(
            "get_contact_telemetry",
            lua.create_function(move |lua, (scene_handle, socket_id): (i64, String)| {
                if scene_handle == 0 || socket_id.is_empty() {
                    return Ok(mlua::Value::Nil);
                }
                let qs = qs_corridor
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let Some(tel) = qs.corridor_telemetry.get(&(scene_handle as u64, socket_id))
                else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("depth_m", tel.depth_m)?;
                tbl.set("normalized_depth", tel.normalized_depth)?;
                tbl.set("radial_offset_x", tel.radial_offset_m[0])?;
                tbl.set("radial_offset_z", tel.radial_offset_m[1])?;
                tbl.set("radial_strain", tel.radial_strain)?;
                tbl.set("axial_velocity_mps", tel.axial_velocity_mps)?;
                tbl.set("entry_contact", tel.entry_contact)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let st_spring = Arc::clone(&staged_triggers);
        host.set(
            "set_spring_bone_scale",
            lua.create_function(move |_, (scene_handle, scale): (i64, f32)| {
                if scene_handle == 0 || !scale.is_finite() {
                    return Ok(false);
                }
                let clamped = scale.max(0.0);
                let mut guard = st_spring.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError(
                        "staged action limit exceeded".into(),
                    ));
                }
                guard.push(DeferredPluginAction::SetSpringBoneScale {
                    scene: scene_handle as u64,
                    scale: clamped,
                });
                Ok(true)
            })?,
        )?;

        let st_garment = Arc::clone(&staged_triggers);
        host.set(
            "set_garment_state",
            lua.create_function(
                move |_, (actor_handle, slot_val, state_val): (i64, mlua::Value, mlua::Value)| {
                    if actor_handle == 0 {
                        return Ok(false);
                    }
                    let Some(slot) = parse_garment_slot(&slot_val)? else {
                        return Ok(false);
                    };
                    let Some(state) = parse_garment_state(&state_val)? else {
                        return Ok(false);
                    };
                    let (raw, gen) = unpack_opaque_handle(actor_handle as u64);
                    let mut guard = st_garment.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::SetGarmentState {
                        actor: EntityHandle::new(raw, gen),
                        slot,
                        state,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let qs_garment = Arc::clone(&query_state);
        host.set(
            "get_garment_state",
            lua.create_function(move |lua, (actor_handle, slot_val): (i64, mlua::Value)| {
                if actor_handle == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let Some(slot) = parse_garment_slot(&slot_val)? else {
                    return Ok(mlua::Value::Nil);
                };
                let (raw, gen) = unpack_opaque_handle(actor_handle as u64);
                let actor = EntityHandle::new(raw, gen);
                let qs = qs_garment
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let Some(&st) = qs.garment_states.get(&(actor, slot)) else {
                    return Ok(mlua::Value::Nil);
                };
                let Some(name) = garment_state_name(st) else {
                    return Ok(mlua::Value::Nil);
                };
                Ok(mlua::Value::String(lua.create_string(name)?))
            })?,
        )?;

        let st_meter = Arc::clone(&staged_triggers);
        host.set(
            "set_custom_meter",
            lua.create_function(
                move |_,
                      (actor_handle, key, value, decay_opt, min_opt, max_opt): (
                    i64,
                    String,
                    f32,
                    Option<f32>,
                    Option<f32>,
                    Option<f32>,
                )| {
                    if actor_handle == 0 || key.is_empty() || !value.is_finite() {
                        return Ok(false);
                    }
                    validate_key_len(&key, "meter key")?;
                    let decay_per_sec = decay_opt.unwrap_or(0.0);
                    let min = min_opt.unwrap_or(0.0);
                    let max = max_opt.unwrap_or(1.0);
                    if !decay_per_sec.is_finite() || !min.is_finite() || !max.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_meter.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetCustomMeter {
                        actor_handle: actor_handle as u64,
                        key,
                        value,
                        decay_per_sec,
                        min,
                        max,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_add_tag = Arc::clone(&staged_triggers);
        host.set(
            "add_status_tag",
            lua.create_function(
                move |_, (actor_handle, tag, duration_opt): (i64, String, Option<f64>)| {
                    if actor_handle == 0 || tag.is_empty() {
                        return Ok(false);
                    }
                    if duration_opt.is_some_and(|d| !d.is_finite() || d <= 0.0) {
                        return Ok(false);
                    }
                    validate_key_len(&tag, "tag")?;
                    let mut guard = st_add_tag.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::AddStatusTag {
                        actor_handle: actor_handle as u64,
                        tag,
                        duration_sec: duration_opt,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_rem_tag = Arc::clone(&staged_triggers);
        host.set(
            "remove_status_tag",
            lua.create_function(move |_, (actor_handle, tag): (i64, String)| {
                if actor_handle == 0 || tag.is_empty() {
                    return Ok(false);
                }
                validate_key_len(&tag, "tag")?;
                let mut guard = st_rem_tag.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::RemoveStatusTag {
                    actor_handle: actor_handle as u64,
                    tag,
                });
                Ok(true)
            })?,
        )?;

        let st_emit = Arc::clone(&staged_triggers);
        host.set(
            "emit_event",
            lua.create_function(
                move |_, (topic_str, actor_opt, payload_opt): (String, Option<i64>, Option<mlua::Value>)| {
                    if topic_str.is_empty() {
                        return Ok(false);
                    }
                    validate_key_len(&topic_str, "topic")?;
                    let payload_hash = match payload_opt {
                        Some(mlua::Value::String(s)) => {
                            let s_ref = s.to_str()?;
                            validate_key_len(&s_ref, "payload")?;
                            hash_canonical_str(&s_ref)
                        }
                        Some(mlua::Value::Integer(n)) => n as u64,
                        _ => 0,
                    };
                    let mut guard = st_emit.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::EmitCustomEvent {
                        sender_hash: plugin_id_hash,
                        topic_hash: hash_canonical_str(&topic_str),
                        actor_handle: actor_opt.unwrap_or(0) as u64,
                        payload_hash,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let qs_save_read = Arc::clone(&query_state);
        let save_plugin_id = plugin_name.clone();
        host.set(
            "get_save_data",
            lua.create_function(move |_, key: String| {
                validate_key_len(&key, "save key")?;
                let qs = qs_save_read
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs
                    .plugin_data
                    .get(&save_plugin_id)
                    .and_then(|kv| kv.get(&key))
                    .cloned())
            })?,
        )?;

        let st_save_write = Arc::clone(&staged_triggers);
        let save_plugin_id_w = plugin_name.clone();
        host.set(
            "set_save_data",
            lua.create_function(move |_, (key, value): (String, String)| {
                if key.is_empty() || value.len() > 4096 {
                    return Ok(false);
                }
                validate_key_len(&key, "save key")?;
                let mut guard = st_save_write.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SetPluginData {
                    plugin_id: save_plugin_id_w.clone(),
                    key,
                    value,
                });
                Ok(true)
            })?,
        )?;

        // --- Stage 10B-1 Entity Tagging, Wearables, Police BOLO & Live Layer Trace ---
        let qs_tags = Arc::clone(&query_state);
        host.set(
            "get_entity_tags",
            lua.create_function(move |lua, actor_handle: i64| {
                let out = lua.create_table()?;
                let h = actor_handle as u64;
                if h == 0 {
                    return Ok(out);
                }
                let qs = qs_tags
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                if let Some(tags) = qs.entity_tags.get(&h) {
                    for (idx, t) in tags.iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("tag", t.tag.clone())?;
                        row.set("pack_id", t.pack_id.clone())?;
                        row.set("rule_id", t.rule_id.clone())?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let qs_has_tag = Arc::clone(&query_state);
        host.set(
            "has_entity_tag",
            lua.create_function(move |_, (actor_handle, tag_str): (i64, String)| {
                let h = actor_handle as u64;
                if h == 0 || tag_str.is_empty() {
                    return Ok(false);
                }
                let qs = qs_has_tag
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs
                    .entity_tags
                    .get(&h)
                    .is_some_and(|list| list.iter().any(|t| t.tag == tag_str)))
            })?,
        )?;

        let qs_wear = Arc::clone(&query_state);
        host.set(
            "get_wearables",
            lua.create_function(move |lua, actor_handle: i64| {
                let h = actor_handle as u64;
                if h == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let qs = qs_wear
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let Some(w) = qs.actor_wearables.get(&h) else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("bits", w.wearables_bits)?;
                tbl.set("hat", (w.wearables_bits & (1 << 0)) != 0)?;
                tbl.set("glasses", (w.wearables_bits & (1 << 1)) != 0)?;
                tbl.set("mask", (w.wearables_bits & (1 << 2)) != 0)?;
                tbl.set("jacket", (w.wearables_bits & (1 << 3)) != 0)?;
                tbl.set("gloves", (w.wearables_bits & (1 << 4)) != 0)?;
                tbl.set("bag", (w.wearables_bits & (1 << 5)) != 0)?;
                tbl.set("exposed_torso", (w.wearables_bits & (1 << 6)) != 0)?;
                tbl.set("exposed_lower", (w.wearables_bits & (1 << 7)) != 0)?;
                tbl.set("uniform", (w.wearables_bits & (1 << 8)) != 0)?;
                tbl.set("outfit_hash", w.outfit_hash as i64)?;
                tbl.set("bolo_match", w.bolo_match)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let qs_bolo = Arc::clone(&query_state);
        host.set(
            "get_police_bolo",
            lua.create_function(move |lua, actor_opt: Option<i64>| {
                let qs = qs_bolo
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let tbl = lua.create_table()?;
                tbl.set("active", qs.police_bolo.active)?;
                tbl.set("described_wearables", qs.police_bolo.described_wearables)?;
                tbl.set("recognition_confidence", qs.police_bolo.recognition_confidence)?;
                let target = actor_opt.map(|h| h as u64).unwrap_or(qs.player_handle);
                let match_score = qs
                    .actor_wearables
                    .get(&target)
                    .map_or(qs.police_bolo.recognition_confidence, |w| w.bolo_match);
                tbl.set("match_score", match_score)?;
                Ok(tbl)
            })?,
        )?;

        let st_wear = Arc::clone(&staged_triggers);
        host.set(
            "set_wearable",
            lua.create_function(
                move |_, (actor_handle, wearable_name, equipped, prop_hash_opt): (i64, String, bool, Option<i64>)| {
                    if actor_handle == 0 || wearable_name.is_empty() {
                        return Ok(false);
                    }
                    let bit = match wearable_name.trim().to_ascii_lowercase().as_str() {
                        "hat" => 1u32 << 0,
                        "glasses" => 1u32 << 1,
                        "mask" => 1u32 << 2,
                        "jacket" => 1u32 << 3,
                        "gloves" => 1u32 << 4,
                        "bag" => 1u32 << 5,
                        "exposed_torso" => 1u32 << 6,
                        "exposed_lower" => 1u32 << 7,
                        "uniform" => 1u32 << 8,
                        _ => return Ok(false),
                    };
                    let mut guard = st_wear.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetWearableProp {
                        actor_handle: actor_handle as u64,
                        wearable_bits: bit,
                        equipped,
                        prop_hash: prop_hash_opt.unwrap_or(0) as u64,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let qs_trace = Arc::clone(&query_state);
        host.set(
            "trace_anim_layers",
            lua.create_function(move |lua, actor_handle: i64| {
                let out = lua.create_table()?;
                let h = actor_handle as u64;
                if h == 0 {
                    return Ok(out);
                }
                let qs = qs_trace
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                if let Some(entries) = qs.layer_traces.get(&h) {
                    for (idx, tr) in entries.iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("pack_id", tr.pack_id.clone())?;
                        row.set("layer_id", tr.layer_id.clone())?;
                        row.set("slot", tr.slot.clone())?;
                        row.set("priority", tr.priority)?;
                        row.set("matched", tr.matched)?;
                        row.set("selected", tr.selected)?;
                        row.set("reason", tr.reason.clone())?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let qs_vehicles = Arc::clone(&query_state);
        host.set(
            "get_vehicles",
            lua.create_function(move |lua, ()| {
                let qs = qs_vehicles
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let out = lua.create_table()?;
                for (idx, v) in qs.vehicles.iter().enumerate() {
                    let row = lua.create_table()?;
                    row.set("handle", v.handle as i64)?;
                    row.set("model_hash", v.model_hash as i64)?;
                    row.set("class_hash", v.class_hash as i64)?;
                    row.set("seat_count", v.seat_count)?;
                    row.set("occupant_count", v.occupant_count)?;
                    row.set("x", v.pos_xyz[0])?;
                    row.set("y", v.pos_xyz[1])?;
                    row.set("z", v.pos_xyz[2])?;
                    row.set("engine_running", v.engine_running)?;
                    row.set("locked", v.locked)?;
                    out.set(idx + 1, row)?;
                }
                Ok(out)
            })?,
        )?;

        let qs_clock = Arc::clone(&query_state);
        host.set(
            "get_game_clock",
            lua.create_function(move |_, ()| {
                let qs = qs_clock
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.game_clock_sec)
            })?,
        )?;

        let st_acq_lease = Arc::clone(&staged_triggers);
        host.set(
            "acquire_lease",
            lua.create_function(
                move |_,
                      (actor_handle, scope_val, priority_opt, ttl_opt, mask_opt): (
                    i64,
                    mlua::Value,
                    Option<i32>,
                    Option<f32>,
                    Option<u32>,
                )| {
                    if actor_handle == 0 {
                        return Ok(false);
                    }
                    let scope: u8 = match scope_val {
                        mlua::Value::Integer(i) if (0..=5).contains(&i) => i as u8,
                        mlua::Value::Number(n) if (0.0..=5.0).contains(&n) => n as u8,
                        mlua::Value::String(s) => {
                            let s = s.to_str().map_err(|e| {
                                mlua::Error::RuntimeError(format!("invalid scope string: {e}"))
                            })?;
                            match s.trim().to_ascii_lowercase().as_str() {
                                "observe_only" | "observe" => 0,
                                "gaze_and_speech" | "gaze" | "speech" => 1,
                                "upper_body_gesture" | "upper_body" => 2,
                                "full_body_scene" | "full_body" => 3,
                                "vehicle_seat" | "vehicle" => 4,
                                "appearance" => 5,
                                _ => return Ok(false),
                            }
                        }
                        _ => return Ok(false),
                    };
                    let mut guard = st_acq_lease.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::AcquireLease {
                        actor_handle: actor_handle as u64,
                        owner_hash: plugin_id_hash,
                        scope,
                        priority: priority_opt.unwrap_or(0),
                        ttl_sec: ttl_opt,
                        emergency_mask: mask_opt.unwrap_or(0b101101),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_rel_lease = Arc::clone(&staged_triggers);
        host.set(
            "release_leases",
            lua.create_function(move |_, ()| {
                let mut guard = st_rel_lease.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::ReleaseOwnerLeases {
                    owner_hash: plugin_id_hash,
                });
                Ok(true)
            })?,
        )?;

        let st_conseq = Arc::clone(&staged_triggers);
        host.set(
            "propose_consequence",
            lua.create_function(
                move |_,
                      (target_actor, category, consequence, priority, weight, handoff_scene_opt): (
                    i64,
                    String,
                    String,
                    i32,
                    f32,
                    Option<String>,
                )| {
                    if target_actor == 0
                        || category.is_empty()
                        || consequence.is_empty()
                        || !weight.is_finite()
                        || weight <= 0.0
                    {
                        return Ok(false);
                    }
                    let mut guard = st_conseq.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    let handoff_scene_hash = handoff_scene_opt
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .map(hash_canonical_str)
                        .unwrap_or(0);
                    guard.push(DeferredPluginAction::ProposeConsequence {
                        plugin_id_hash,
                        target_actor: target_actor as u64,
                        category_hash: hash_canonical_str(&category),
                        consequence_hash: hash_canonical_str(&consequence),
                        priority,
                        weight,
                        handoff_scene_hash,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_lethal = Arc::clone(&staged_triggers);
        host.set(
            "set_lethal_interception",
            lua.create_function(
                move |_, (actor_handle, enabled, floor_opt): (i64, bool, Option<f32>)| {
                    let floor = floor_opt.unwrap_or(0.05);
                    if actor_handle == 0 || !floor.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_lethal.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetLethalInterception {
                        actor_handle: actor_handle as u64,
                        enabled,
                        floor_health_norm: floor.clamp(0.0, 1.0),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_pacify = Arc::clone(&staged_triggers);
        host.set(
            "set_pacified",
            lua.create_function(
                move |_, (actor_a, actor_b, pacified, clear_combat_opt): (i64, i64, bool, Option<bool>)| {
                    if actor_a == 0 || actor_b == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_pacify.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetBidirectionalPacify {
                        actor_a: actor_a as u64,
                        actor_b: actor_b as u64,
                        pacified,
                        clear_combat: clear_combat_opt.unwrap_or(true),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_vip = Arc::clone(&staged_triggers);
        host.set(
            "promote_actor_vip",
            lua.create_function(move |_, (actor_handle, alias_opt): (i64, Option<String>)| {
                if actor_handle == 0 {
                    return Ok(false);
                }
                let mut guard = st_vip.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::PromoteActorVip {
                    actor_handle: actor_handle as u64,
                    alias: alias_opt.filter(|s| !s.is_empty()),
                });
                Ok(true)
            })?,
        )?;

        let st_gtimer = Arc::clone(&staged_triggers);
        host.set(
            "set_game_timer",
            lua.create_function(
                move |_, (actor_handle, key, delay_game_sec, repeat_opt): (i64, String, f64, Option<f64>)| {
                    if actor_handle == 0
                        || key.is_empty()
                        || !delay_game_sec.is_finite()
                        || delay_game_sec < 0.0
                    {
                        return Ok(false);
                    }
                    if let Some(r) = repeat_opt {
                        if !r.is_finite() || r <= 0.0 {
                            return Ok(false);
                        }
                    }
                    let mut guard = st_gtimer.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetGameTimer {
                        actor_handle: actor_handle as u64,
                        key,
                        delay_game_sec,
                        repeat_sec: repeat_opt,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_hotkey = Arc::clone(&staged_triggers);
        host.set(
            "register_hotkey",
            lua.create_function(
                move |_,
                      (action_id, label, vk_code, modifiers_opt, allow_conflict_opt): (
                    String,
                    String,
                    u32,
                    Option<Vec<String>>,
                    Option<bool>,
                )| {
                    if action_id.is_empty() || label.is_empty() || vk_code == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_hotkey.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    let mods = modifiers_opt
                        .as_deref()
                        .map(backlot_menu::KeyModifiers::from_names)
                        .unwrap_or(backlot_menu::KeyModifiers::NONE);
                    guard.push(DeferredPluginAction::RegisterHotkey {
                        owner_id: plugin_id_hash,
                        owner_name: format!("lua:{plugin_id_hash:#x}"),
                        action_id_hash: hash_canonical_str(&action_id),
                        label,
                        vk_code,
                        modifiers: mods.bits(),
                        allow_conflict: allow_conflict_opt.unwrap_or(false),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let qs_menu_toggle = Arc::clone(&query_state);
        host.set(
            "get_menu_toggle",
            lua.create_function(move |_, item_id: String| {
                validate_key_len(&item_id, "menu item_id")?;
                if item_id.is_empty() {
                    return Ok(None::<bool>);
                }
                let hash = hash_canonical_str(&item_id);
                let qs = qs_menu_toggle
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(match qs.menu_values.get(&hash) {
                    Some(MenuConfigValue::Toggle(v)) => Some(*v),
                    _ => None,
                })
            })?,
        )?;

        let qs_menu_slider = Arc::clone(&query_state);
        host.set(
            "get_menu_slider",
            lua.create_function(move |_, item_id: String| {
                validate_key_len(&item_id, "menu item_id")?;
                if item_id.is_empty() {
                    return Ok(None::<f32>);
                }
                let hash = hash_canonical_str(&item_id);
                let qs = qs_menu_slider
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(match qs.menu_values.get(&hash) {
                    Some(MenuConfigValue::Slider(v)) => Some(*v),
                    _ => None,
                })
            })?,
        )?;

        let qs_menu_choice = Arc::clone(&query_state);
        host.set(
            "get_menu_choice",
            lua.create_function(move |_, item_id: String| {
                validate_key_len(&item_id, "menu item_id")?;
                if item_id.is_empty() {
                    return Ok(None::<usize>);
                }
                let hash = hash_canonical_str(&item_id);
                let qs = qs_menu_choice
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(match qs.menu_values.get(&hash) {
                    Some(MenuConfigValue::Choice(idx)) => Some(*idx),
                    _ => None,
                })
            })?,
        )?;

        let native_prompts_ref = Arc::clone(&staged_prompts);
        host.set(
            "register_native_prompt",
            lua.create_function(
                move |_, (id_str, label, opts_opt): (String, String, Option<Table>)| {
                    let mut scene_id_str = String::new();
                    let mut input_hint = String::new();
                    let mut priority = 0i32;
                    let mut mode_str = "press".to_string();
                    let mut hold_ms = None;
                    let mut mash_count = None;
                    let mut target_entity: Option<u64> = None;
                    let mut group_id = 0u64;
                    let mut tab_index = 0u8;
                    let mut radius_m = 0.0f32;
                    let mut visible = true;
                    let mut enabled = true;

                    if let Some(tbl) = opts_opt {
                        if let Some(s) = tbl.get::<Option<String>>("scene_id")? {
                            validate_key_len(&s, "scene_id")?;
                            scene_id_str = s;
                        }
                        if let Some(h) = tbl.get::<Option<String>>("input_hint")? {
                            if h.len() > MAX_UI_LABEL_LEN {
                                return Err(mlua::Error::RuntimeError(
                                    "input_hint exceeds MAX_UI_LABEL_LEN".into(),
                                ));
                            }
                            input_hint = h;
                        }
                        if let Some(p) = tbl.get::<Option<i32>>("priority")? {
                            priority = p;
                        }
                        if let Some(m) = tbl.get::<Option<String>>("mode")? {
                            mode_str = m;
                        }
                        hold_ms = tbl.get::<Option<u32>>("hold_ms")?;
                        mash_count = tbl.get::<Option<u16>>("mash_count")?;
                        if let Some(t) = tbl.get::<Option<i64>>("target_entity")? {
                            if t != 0 {
                                target_entity = Some(t as u64);
                            }
                        }
                        match tbl.get::<mlua::Value>("group_id")? {
                            mlua::Value::Integer(i) => group_id = i as u64,
                            mlua::Value::String(s) => {
                                let gs = s.to_str()?;
                                validate_key_len(&gs, "group_id")?;
                                group_id = hash_optional_key(&gs);
                            }
                            _ => {}
                        }
                        if let Some(ti) = tbl.get::<Option<u8>>("tab_index")? {
                            tab_index = ti;
                        }
                        if let Some(r) = tbl.get::<Option<f32>>("radius_m")? {
                            if !r.is_finite() || r < 0.0 {
                                return Ok(false);
                            }
                            radius_m = r;
                        }
                        if let Some(v) = tbl.get::<Option<bool>>("visible")? {
                            visible = v;
                        }
                        if let Some(e) = tbl.get::<Option<bool>>("enabled")? {
                            enabled = e;
                        }
                    }

                    let mode = match mode_str.trim().to_ascii_lowercase().as_str() {
                        "press" => PromptMode::Press,
                        "release" => PromptMode::Release,
                        "hold" => PromptMode::Hold {
                            duration_ms: hold_ms.unwrap_or(1000),
                        },
                        "mash" => PromptMode::Mash {
                            count: mash_count.unwrap_or(5).max(1),
                        },
                        _ => return Ok(false),
                    };

                    stage_upsert(
                        &native_prompts_ref,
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
                            mode,
                            target_entity,
                            group_id,
                            tab_index,
                            radius_m,
                            visible,
                            enabled,
                        },
                    )
                },
            )?,
        )?;

        let st_rem_prompt = Arc::clone(&staged_triggers);
        host.set(
            "remove_prompt",
            lua.create_function(move |_, id_str: String| {
                validate_key_len(&id_str, "UI id")?;
                if id_str.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_rem_prompt.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::RemovePrompt {
                    id_hash: hash_canonical_str(&id_str),
                });
                Ok(true)
            })?,
        )?;

        let st_state_prompt = Arc::clone(&staged_triggers);
        host.set(
            "set_prompt_state",
            lua.create_function(move |_, (id_str, visible, enabled): (String, bool, bool)| {
                validate_key_len(&id_str, "UI id")?;
                if id_str.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_state_prompt.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SetPromptState {
                    id_hash: hash_canonical_str(&id_str),
                    visible,
                    enabled,
                });
                Ok(true)
            })?,
        )?;

        let st_inj_event = Arc::clone(&staged_triggers);
        host.set(
            "inject_game_event",
            lua.create_function(
                move |_, (event_hash_val, opts_opt): (mlua::Value, Option<Table>)| {
                    let event_hash = match event_hash_val {
                        mlua::Value::Integer(i) => i as u32,
                        mlua::Value::String(s) => {
                            let name = s.to_str()?;
                            validate_key_len(&name, "event_hash")?;
                            if name.is_empty() {
                                0
                            } else {
                                joaat_u32(&name)
                            }
                        }
                        _ => return Ok(false),
                    };
                    if event_hash == 0 {
                        return Ok(false);
                    }

                    let mut source_actor = 0u64;
                    let mut target_actor = 0u64;
                    let mut pos_xyz = [0.0f32; 3];
                    let mut radius_m = 15.0f32;

                    if let Some(tbl) = opts_opt {
                        if let Some(s) = tbl.get::<Option<i64>>("source_actor")? {
                            source_actor = s as u64;
                        }
                        if let Some(t) = tbl.get::<Option<i64>>("target_actor")? {
                            target_actor = t as u64;
                        }
                        if let Some(pos_tbl) = tbl.get::<Option<Table>>("pos")? {
                            let (x, y, z) = if pos_tbl.contains_key("x")?
                                || pos_tbl.contains_key("y")?
                                || pos_tbl.contains_key("z")?
                            {
                                (
                                    pos_tbl.get::<Option<f32>>("x")?.unwrap_or(0.0),
                                    pos_tbl.get::<Option<f32>>("y")?.unwrap_or(0.0),
                                    pos_tbl.get::<Option<f32>>("z")?.unwrap_or(0.0),
                                )
                            } else {
                                (
                                    pos_tbl.get::<Option<f32>>(1)?.unwrap_or(0.0),
                                    pos_tbl.get::<Option<f32>>(2)?.unwrap_or(0.0),
                                    pos_tbl.get::<Option<f32>>(3)?.unwrap_or(0.0),
                                )
                            };
                            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                                return Ok(false);
                            }
                            pos_xyz = [x, y, z];
                        }
                        if let Some(r) = tbl.get::<Option<f32>>("radius_m")? {
                            if !r.is_finite() || r < 0.0 {
                                return Ok(false);
                            }
                            radius_m = r;
                        }
                    }

                    let mut guard = st_inj_event.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::InjectGameEvent {
                        event_hash,
                        source_actor,
                        target_actor,
                        pos_xyz,
                        radius_m,
                    });
                    Ok(true)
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
            allow_on_frame: false,
            hook_counter,
            hook_budget,
            hook_tripped,
            active_tick,
            empty_query_state,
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
            committed_hotkeys: Mutex::new(HotkeyRegistry::new()),
        })
    }

    pub fn plugin_name(&self) -> &str {
        &self.plugin_name
    }

    pub fn plugin_id_hash(&self) -> u64 {
        self.plugin_id_hash
    }

    /// Enable or disable the opt-in Tier 3 `on_frame(ev)` callback for this Lua sandbox.
    pub fn set_allow_on_frame(&mut self, allow: bool) {
        self.allow_on_frame = allow;
    }

    pub fn allow_on_frame(&self) -> bool {
        self.allow_on_frame
    }

    /// Map a `HookKind` to its canonical Lua global callback function name.
    pub const fn lua_callback_name(kind: HookKind) -> &'static str {
        match kind {
            HookKind::OnSceneStart => "on_scene_start",
            HookKind::OnSceneEnd => "on_scene_end",
            HookKind::OnInputOverride => "on_input_override",
            HookKind::OnTick1Hz => "on_tick_1hz",
            HookKind::OnL2Prompt => "on_l2_prompt",
            HookKind::OnPromptSelected => "on_prompt_selected",
            HookKind::OnRadialSelected => "on_radial_selected",
            HookKind::OnMenuAction => "on_menu_action",
            HookKind::OnCustomEvent => "on_custom_event",
            HookKind::OnWitnessAlert => "on_witness_alert",
            HookKind::OnPreDeath => "on_pre_death",
            HookKind::OnConsequenceResolve => "on_consequence_resolve",
            HookKind::OnHandoff => "on_handoff",
            HookKind::OnGameTimer => "on_game_timer",
            HookKind::OnHotkey => "on_hotkey",
            HookKind::OnTickSim => "on_tick_sim",
            HookKind::OnFrame => "on_frame",
            HookKind::OnGarmentStateChanged => "on_garment_state_changed",
            HookKind::OnApproachFailed => "on_approach_failed",
        }
    }

    /// Effective instruction budget enforced for `kind` (tighter caps for `OnTickSim` and `OnFrame`).
    pub fn instruction_budget_for_hook(&self, kind: HookKind) -> u64 {
        let tier_cap = match kind {
            HookKind::OnTickSim => DEFAULT_LUA_SIM_TICK_INSTRUCTION_BUDGET,
            HookKind::OnFrame => DEFAULT_LUA_FRAME_INSTRUCTION_BUDGET,
            _ => self.instruction_budget,
        };
        self.instruction_budget.min(tier_cap).max(1_000)
    }

    /// Returns `true` if the loaded Lua script defines the global function for `kind`
    /// (and, for `HookKind::OnFrame`, has the `on_frame` capability enabled).
    pub fn has_hook_callback(&self, kind: HookKind) -> bool {
        if kind == HookKind::OnFrame && !self.allow_on_frame {
            return false;
        }
        let fn_name = Self::lua_callback_name(kind);
        self.lua.globals().get::<Function>(fn_name).is_ok()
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

    /// Drain committed top-level `host.register_hotkey(...)` registrations into `target`.
    pub fn drain_hotkeys_into(&self, target: &mut HotkeyRegistry) {
        if let Ok(mut hk) = self.committed_hotkeys.lock() {
            let drained = std::mem::take(&mut *hk);
            for reg in drained.all() {
                let _ = target.register(reg.clone());
            }
        }
    }

    fn clear_staged_hotkeys(&self) {
        if let Ok(mut g) = self.staged_triggers.lock() {
            g.retain(|act| !matches!(act, DeferredPluginAction::RegisterHotkey { .. }));
        }
    }

    fn commit_staged_hotkeys(&self) {
        let regs: Vec<DeferredPluginAction> = if let Ok(mut g) = self.staged_triggers.lock() {
            std::mem::take(&mut *g)
        } else {
            Vec::new()
        };
        if let Ok(mut hk) = self.committed_hotkeys.lock() {
            for act in regs {
                if let DeferredPluginAction::RegisterHotkey {
                    owner_id,
                    owner_name,
                    action_id_hash,
                    label,
                    vk_code,
                    modifiers,
                    allow_conflict,
                } = act
                {
                    let chord = KeyChord::new(
                        vk_code,
                        KeyModifiers::from_bits_truncate(modifiers).bits(),
                    );
                    let _ = hk.register(HotkeyRegistration {
                        action_id_hash,
                        owner_id,
                        owner_name,
                        label,
                        default_chord: chord,
                        active_chord: chord,
                        allow_conflict,
                    });
                }
            }
        }
    }

    pub fn load_script(&self, source: &str) -> Result<(), LuaSandboxError> {
        self.clear_staged_ui_and_menu();
        self.clear_staged_hotkeys();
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
                self.commit_staged_hotkeys();
                Ok(())
            }
            Err(err) => {
                self.clear_staged_ui_and_menu();
                self.clear_staged_hotkeys();
                Err(err)
            }
        }
    }

    /// Invoke a named Lua event callback (e.g., `on_scene_start`, `on_tick_1hz`, `on_tick_sim`,
    /// opt-in `on_frame`), returning `HookResult::Handled` if the script returns `"handled"`,
    /// else `PassThrough`.
    pub fn invoke_hook(
        &self,
        event: &HookEvent,
        ctx: &mut HookDispatchContext,
    ) -> Result<HookResult, SdkStatus> {
        let Some(kind) = event.hook_kind() else {
            return Err(SdkStatus::InvalidHandle);
        };
        if kind == HookKind::OnFrame && !self.allow_on_frame {
            return Ok(HookResult::PassThrough);
        }
        let fn_name = Self::lua_callback_name(kind);
        let budget = self.instruction_budget_for_hook(kind);
        let is_periodic = matches!(
            kind,
            HookKind::OnTick1Hz | HookKind::OnTickSim | HookKind::OnFrame
        );
        let delta_sec = if is_periodic && event.param_hash != 0 {
            event.delta_sec()
        } else {
            ctx.query.delta_sec
        };
        let delta_ms = if is_periodic && event.param_hash != 0 {
            event.delta_ms()
        } else {
            delta_sec * 1_000.0
        };

        self.active_tick.store(event.tick, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = Arc::clone(&ctx.query);
        }
        if let Ok(mut g) = self.staged_aborts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_triggers.lock() {
            g.clear();
        }
        self.clear_staged_ui_and_menu();

        let res = self.with_instruction_budget_limit(budget, || {
            let globals = self.lua.globals();
            let Ok(func) = globals.get::<Function>(fn_name) else {
                return Ok(HookResult::PassThrough);
            };
            let ev_view = HookEventView {
                tick: event.tick,
                scene_handle: event.scene_handle,
                actor_handle: event.actor_handle,
                param_hash: event.param_hash,
                delta_sec,
                delta_ms,
                active_tick: Arc::clone(&self.active_tick),
            };

            let ret: Option<String> = func.call(ev_view)?;
            if ret.as_deref() == Some("handled") {
                Ok(HookResult::Handled)
            } else {
                Ok(HookResult::PassThrough)
            }
        });

        // Invalidate epoch and release the shared query snapshot so host Arc refcount returns to 1.
        self.active_tick.store(u64::MAX, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = Arc::clone(&self.empty_query_state);
        }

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
                        let _ = ctx.queue_deferred_action(action);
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
        self.with_instruction_budget_limit(self.instruction_budget, f)
    }

    fn with_instruction_budget_limit<T, F>(&self, budget: u64, f: F) -> Result<T, LuaSandboxError>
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::{HookEvent, HookKind};
    use crate::hooks::CorridorTelemetrySnapshot;

    #[test]
    fn phase4_wave4c_lua_host_apis_work_and_validate() {
        let sb = LuaPluginSandbox::new(
            "wave4c_test",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .expect("create sandbox");

        sb.load_script(
            r#"
            function on_tick_1hz(ev)
                local t = host.get_contact_telemetry(42, "mouth")
                assert(t ~= nil, "expected telemetry")
                assert(math.abs(t.depth_m - 0.12) < 1e-5)
                assert(math.abs(t.normalized_depth - 0.6) < 1e-5)
                assert(math.abs(t.radial_offset_x - 0.01) < 1e-5)
                assert(math.abs(t.radial_offset_z - (-0.02)) < 1e-5)
                assert(math.abs(t.radial_strain - 0.25) < 1e-5)
                assert(math.abs(t.axial_velocity_mps - 0.45) < 1e-5)
                assert(t.entry_contact == true)
                assert(host.get_contact_telemetry(42, "missing") == nil)

                assert(host.set_scene_phase_warp(42, "snap_apex") == true)
                assert(host.set_scene_phase_warp(42, 3) == true)
                assert(host.set_scene_phase_warp(42, "bogus") == false)
                assert(host.set_scene_phase_warp(42, 9) == false)

                assert(host.set_spring_bone_scale(42, 0.75) == true)
                assert(host.set_spring_bone_scale(42, -2.0) == true)
                assert(host.set_spring_bone_scale(42, 0/0) == false)

                assert(host.jump_to_node(42, "n1") == true)
                assert(host.jump_to_node(42, "n2", { match_mode = "best_pose" }) == true)
                assert(host.jump_to_node(42, "n3", { match_mode = "match_phase" }) == true)
                assert(host.jump_to_node(42, "n4", { match_mode = "none" }) == true)
                assert(host.jump_to_node(42, "n5", { match_mode = "invalid" }) == false)
                return "handled"
            end
            "#,
        )
        .expect("load script");

        let mut query = HookQueryState::default();
        query.corridor_telemetry.insert(
            (42, "mouth".to_string()),
            CorridorTelemetrySnapshot {
                depth_m: 0.12,
                normalized_depth: 0.6,
                radial_offset_m: [0.01, -0.02],
                radial_strain: 0.25,
                axial_velocity_mps: 0.45,
                entry_contact: true,
            },
        );
        let mut ctx = HookDispatchContext::with_query_state(vec![42], query);
        let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 42, 0, 0);
        sb.invoke_hook(&ev, &mut ctx).expect("invoke hook");

        let actions = ctx.drain_actions();
        assert_eq!(
            actions,
            vec![
                DeferredPluginAction::SetScenePhaseWarp {
                    scene: 42,
                    profile: 1,
                },
                DeferredPluginAction::SetScenePhaseWarp {
                    scene: 42,
                    profile: 3,
                },
                DeferredPluginAction::SetSpringBoneScale {
                    scene: 42,
                    scale: 0.75,
                },
                DeferredPluginAction::SetSpringBoneScale {
                    scene: 42,
                    scale: 0.0,
                },
                DeferredPluginAction::JumpToSceneNode {
                    scene_id: 42,
                    node_id: "n1".into(),
                    match_mode: 0,
                },
                DeferredPluginAction::JumpToSceneNode {
                    scene_id: 42,
                    node_id: "n2".into(),
                    match_mode: 1,
                },
                DeferredPluginAction::JumpToSceneNode {
                    scene_id: 42,
                    node_id: "n3".into(),
                    match_mode: 2,
                },
                DeferredPluginAction::JumpToSceneNode {
                    scene_id: 42,
                    node_id: "n4".into(),
                    match_mode: 0,
                },
            ]
        );
    }

    #[test]
    fn phase5_wave5b_garment_and_appearance_lease_lua_apis_work() {
        let sb = LuaPluginSandbox::new("wave5b.lua", 2 * 1024 * 1024, 50_000).unwrap();
        let actor_handle = crate::abi::pack_opaque_handle(11, 2);
        sb.load_script(
            r#"
            function on_garment_state_changed(ev)
                local cur = host.get_garment_state(ev.actor_handle, "outerwear")
                assert(cur == "open")
                assert(host.get_garment_state(ev.actor_handle, "footwear") == nil)
                assert(host.get_garment_state(ev.actor_handle, "bogus") == nil)
                assert(host.set_garment_state(ev.actor_handle, "outerwear", "removed") == true)
                assert(host.set_garment_state(ev.actor_handle, 4, 2) == true)
                assert(host.set_garment_state(ev.actor_handle, "bogus", "worn") == false)
                assert(host.set_garment_state(ev.actor_handle, "top", "bogus") == false)
                assert(host.acquire_lease(ev.actor_handle, "appearance", 5, 10.0) == true)
                assert(host.acquire_lease(ev.actor_handle, 5, 1) == true)
                return "handled"
            end
        "#,
        )
        .unwrap();

        let mut qs = HookQueryState::default();
        qs.garment_states
            .insert((EntityHandle::new(11, 2), 3), 1); // Outerwear -> Open
        let mut ctx = HookDispatchContext::with_query_state(vec![], qs);
        let ev = HookEvent::new(
            HookKind::OnGarmentStateChanged,
            10,
            0,
            actor_handle,
            (3u64 << 8) | 1u64,
        );
        let res = sb.invoke_hook(&ev, &mut ctx).unwrap();
        assert_eq!(res, HookResult::Handled);
        let actions = ctx.drain_actions();
        assert_eq!(
            actions,
            vec![
                DeferredPluginAction::SetGarmentState {
                    actor: EntityHandle::new(11, 2),
                    slot: 3,
                    state: 3,
                },
                DeferredPluginAction::SetGarmentState {
                    actor: EntityHandle::new(11, 2),
                    slot: 4,
                    state: 2,
                },
                DeferredPluginAction::AcquireLease {
                    actor_handle,
                    owner_hash: sb.plugin_id_hash(),
                    scope: 5,
                    priority: 5,
                    ttl_sec: Some(10.0),
                    emergency_mask: 0b101101,
                },
                DeferredPluginAction::AcquireLease {
                    actor_handle,
                    owner_hash: sb.plugin_id_hash(),
                    scope: 5,
                    priority: 1,
                    ttl_sec: None,
                    emergency_mask: 0b101101,
                },
            ]
        );
    }

    #[test]
    fn milestone3_native_prompts_menu_getters_and_event_injection_work() {
        let sb = LuaPluginSandbox::new("m3_lua", 2 * 1024 * 1024, 50_000).unwrap();
        let target_handle = crate::abi::pack_opaque_handle(22, 3);
        sb.load_script(
            r#"
            function on_tick_1hz(ev)
                assert(host.get_menu_toggle("mod:enabled") == true)
                assert(math.abs(host.get_menu_slider("mod:rate") - 1.5) < 1e-5)
                assert(host.get_menu_choice("mod:style") == 2)
                assert(host.get_menu_toggle("mod:missing") == nil)
                assert(host.get_menu_toggle("") == nil)

                assert(host.register_native_prompt("p:greet", "Greet Stranger", {
                    scene_id = "acme.pack:greet",
                    input_hint = "INPUT_CONTEXT",
                    priority = 75,
                    mode = "hold",
                    hold_ms = 650,
                    target_entity = ev.actor_handle,
                    group_id = "social_prompts",
                    tab_index = 1,
                    radius_m = 3.5,
                    visible = true,
                    enabled = true,
                }) == true)
                assert(host.register_native_prompt("p:bad_mode", "Bad", { mode = "invalid" }) == false)
                assert(host.register_native_prompt("p:bad_rad", "Bad", { radius_m = -1.0 }) == false)

                assert(host.set_prompt_state("p:greet", true, false) == true)
                assert(host.remove_prompt("p:greet") == true)
                assert(host.remove_prompt("") == false)
                assert(host.set_prompt_state("", true, true) == false)

                assert(host.inject_game_event("EVENT_SHOCKING_VISIBLE_WEAPON", {
                    source_actor = ev.actor_handle,
                    target_actor = ev.actor_handle,
                    pos = { x = 1.0, y = 2.0, z = 3.0 },
                    radius_m = 25.0,
                }) == true)
                assert(host.inject_game_event(0x12345678, { pos = { 4.0, 5.0, 6.0 } }) == true)
                assert(host.inject_game_event(0) == false)
                assert(host.inject_game_event("") == false)
                assert(host.inject_game_event(0x1234, { radius_m = -5.0 }) == false)
                return "handled"
            end
            "#,
        )
        .unwrap();

        let mut qs = HookQueryState::default();
        qs.menu_values
            .insert(hash_canonical_str("mod:enabled"), MenuConfigValue::Toggle(true));
        qs.menu_values
            .insert(hash_canonical_str("mod:rate"), MenuConfigValue::Slider(1.5));
        qs.menu_values
            .insert(hash_canonical_str("mod:style"), MenuConfigValue::Choice(2));

        let mut ctx = HookDispatchContext::with_query_state(vec![], qs);
        let ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, target_handle, 0);
        assert_eq!(sb.invoke_hook(&ev, &mut ctx), Ok(HookResult::Handled));

        let mut ui = UiRegistry::default();
        sb.drain_ui_into(&mut ui);
        let prompts = ui.prompts();
        assert_eq!(prompts.len(), 1);
        let p = prompts[0];
        assert_eq!(p.id_hash, hash_canonical_str("p:greet"));
        assert_eq!(p.mode, PromptMode::Hold { duration_ms: 650 });
        assert_eq!(p.target_entity, Some(target_handle));
        assert_eq!(p.group_id, hash_canonical_str("social_prompts"));
        assert_eq!(p.tab_index, 1);
        assert!((p.radius_m - 3.5).abs() < 1e-5);
        assert!(p.visible && p.enabled);

        let actions = ctx.drain_actions();
        assert_eq!(
            actions,
            vec![
                DeferredPluginAction::SetPromptState {
                    id_hash: hash_canonical_str("p:greet"),
                    visible: true,
                    enabled: false,
                },
                DeferredPluginAction::RemovePrompt {
                    id_hash: hash_canonical_str("p:greet"),
                },
                DeferredPluginAction::InjectGameEvent {
                    event_hash: joaat_u32("EVENT_SHOCKING_VISIBLE_WEAPON"),
                    source_actor: target_handle,
                    target_actor: target_handle,
                    pos_xyz: [1.0, 2.0, 3.0],
                    radius_m: 25.0,
                },
                DeferredPluginAction::InjectGameEvent {
                    event_hash: 0x12345678,
                    source_actor: 0,
                    target_actor: 0,
                    pos_xyz: [4.0, 5.0, 6.0],
                    radius_m: 15.0,
                },
            ]
        );
    }
}
