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

use backlot_bridge::{
    hash_canonical_str, EntityHandle, GameplayTag, StateSetOptions, StateTarget, StateValue,
};
use backlot_menu::{MenuHost, MenuItem, MenuTab, MenuValue, MAX_MENU_ITEMS, MAX_MENU_TABS};
use mlua::{
    ChunkMode, Function, HookTriggers, Lua, LuaOptions, MultiValue, RegistryKey, StdLib, Table,
    Thread, ThreadStatus, UserData, UserDataFields, VmState,
};
use thiserror::Error;

use crate::{
    abi::{unpack_opaque_handle, HookEvent, HookKind, HookResult, SdkStatus},
    hooks::{
        ColdQueryProvider, DeferredPluginAction, HookDispatchContext, HookPayloadData,
        HookQueryState, MAX_TRIGGER_SCENE_ACTORS,
    },
    ui::{
        HudMeterEntry, InteractionPrompt, RadialMenuEntry, UiRegistry, MAX_HUD_METERS,
        MAX_PROMPTS, MAX_RADIAL_ENTRIES, MAX_UI_LABEL_LEN,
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
const MAX_MOD_FILE_BYTES: usize = 256 * 1024;
const MAX_SPAWNED_TASKS: usize = 32;
const MAX_SUBSCRIPTIONS_PER_HOOK: usize = 32;
const MAX_EXPORTS_PER_PLUGIN: usize = 64;
const MAX_JSON_DEPTH: usize = 16;
const MAX_JSON_TABLE_ENTRIES: usize = 256;
const MAX_STRING_REPLACE_BYTES: usize = 64 * 1024;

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

fn lua_value_to_json(val: &mlua::Value, depth: usize) -> mlua::Result<serde_json::Value> {
    if depth > MAX_JSON_DEPTH {
        return Err(mlua::Error::RuntimeError(
            "value nesting exceeds maximum depth (16)".into(),
        ));
    }
    match val {
        mlua::Value::Nil => Ok(serde_json::Value::Null),
        mlua::Value::Boolean(b) => Ok(serde_json::Value::Bool(*b)),
        mlua::Value::Integer(i) => Ok(serde_json::Value::Number((*i).into())),
        mlua::Value::Number(f) => {
            if !f.is_finite() {
                return Ok(serde_json::Value::Null);
            }
            Ok(serde_json::Number::from_f64(*f)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null))
        }
        mlua::Value::String(s) => Ok(serde_json::Value::String(s.to_str()?.to_string())),
        mlua::Value::Table(tbl) => {
            let mut count = 0usize;
            let mut is_array = true;
            let mut max_idx = 0usize;
            for pair in tbl.pairs::<mlua::Value, mlua::Value>() {
                let (k, _) = pair?;
                count += 1;
                if count > MAX_JSON_TABLE_ENTRIES {
                    return Err(mlua::Error::RuntimeError(
                        "table exceeds maximum serialized entry count (256)".into(),
                    ));
                }
                match k {
                    mlua::Value::Integer(i) if i >= 1 => {
                        max_idx = max_idx.max(i as usize);
                    }
                    _ => is_array = false,
                }
            }
            if count > 0 && is_array && max_idx == count {
                let mut arr = Vec::with_capacity(count);
                for i in 1..=count {
                    let v: mlua::Value = tbl.get(i)?;
                    arr.push(lua_value_to_json(&v, depth + 1)?);
                }
                Ok(serde_json::Value::Array(arr))
            } else {
                let mut map = serde_json::Map::new();
                for pair in tbl.pairs::<mlua::Value, mlua::Value>() {
                    let (k, v) = pair?;
                    let key_str = match k {
                        mlua::Value::String(s) => s.to_str()?.to_string(),
                        mlua::Value::Integer(i) => i.to_string(),
                        mlua::Value::Number(f) => f.to_string(),
                        mlua::Value::Boolean(b) => b.to_string(),
                        _ => continue,
                    };
                    map.insert(key_str, lua_value_to_json(&v, depth + 1)?);
                }
                Ok(serde_json::Value::Object(map))
            }
        }
        _ => Err(mlua::Error::RuntimeError(
            "unsupported Lua value type for serialization".into(),
        )),
    }
}

fn json_to_lua_value(lua: &Lua, val: &serde_json::Value, depth: usize) -> mlua::Result<mlua::Value> {
    if depth > MAX_JSON_DEPTH {
        return Ok(mlua::Value::Nil);
    }
    match val {
        serde_json::Value::Null => Ok(mlua::Value::Nil),
        serde_json::Value::Bool(b) => Ok(mlua::Value::Boolean(*b)),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(mlua::Value::Integer(i))
            } else if let Some(f) = n.as_f64() {
                Ok(mlua::Value::Number(f))
            } else {
                Ok(mlua::Value::Nil)
            }
        }
        serde_json::Value::String(s) => Ok(mlua::Value::String(lua.create_string(s)?)),
        serde_json::Value::Array(arr) => {
            let tbl = lua.create_table()?;
            for (i, item) in arr.iter().take(MAX_JSON_TABLE_ENTRIES).enumerate() {
                tbl.set(i + 1, json_to_lua_value(lua, item, depth + 1)?)?;
            }
            Ok(mlua::Value::Table(tbl))
        }
        serde_json::Value::Object(map) => {
            let tbl = lua.create_table()?;
            for (k, v) in map.iter().take(MAX_JSON_TABLE_ENTRIES) {
                tbl.set(k.as_str(), json_to_lua_value(lua, v, depth + 1)?)?;
            }
            Ok(mlua::Value::Table(tbl))
        }
    }
}

fn parse_state_target(kind: &str, id: Option<i64>, plugin_id_hash: u64) -> Option<StateTarget> {
    match kind.trim().to_ascii_lowercase().as_str() {
        "world" => Some(StateTarget::World),
        "plugin" => Some(StateTarget::Plugin(
            id.filter(|&v| v != 0).map_or(plugin_id_hash, |v| v as u64),
        )),
        "actor" => id.filter(|&v| v != 0).map(|v| StateTarget::Actor(v as u64)),
        "vehicle" => id
            .filter(|&v| v != 0)
            .map(|v| StateTarget::Vehicle(v as u64)),
        "scene" => id.filter(|&v| v != 0).map(|v| StateTarget::Scene(v as u64)),
        _ => None,
    }
}

fn parse_channel_id(val: &mlua::Value) -> mlua::Result<Option<u8>> {
    match val {
        mlua::Value::Integer(n) if (0..=11).contains(n) => Ok(Some(*n as u8)),
        mlua::Value::Number(f)
            if f.is_finite() && f.fract() == 0.0 && (0.0..=11.0).contains(f) =>
        {
            Ok(Some(*f as u8))
        }
        mlua::Value::String(s) => {
            let name = s.to_str()?;
            Ok(match name.trim().to_ascii_lowercase().as_str() {
                "control_lock" => Some(0),
                "hud_hidden" => Some(1),
                "fast_travel" => Some(2),
                "time_scale" => Some(3),
                "combat_ignored" => Some(4),
                "ambient_suspend" => Some(5),
                "ai_flags" => Some(6),
                "agency_flags" => Some(7),
                "forbid_scene" => Some(8),
                "transform_pin" => Some(9),
                "gravity_scale" => Some(10),
                "invincible" => Some(11),
                _ => None,
            })
        }
        _ => Ok(None),
    }
}

fn parse_hook_kind_name(name: &str) -> Option<HookKind> {
    let norm = name.trim().to_ascii_lowercase();
    let trimmed = norm.strip_prefix("on_").unwrap_or(&norm);
    match trimmed {
        "scene_start" => Some(HookKind::OnSceneStart),
        "scene_end" => Some(HookKind::OnSceneEnd),
        "input_override" => Some(HookKind::OnInputOverride),
        "tick_1hz" => Some(HookKind::OnTick1Hz),
        "l2_prompt" => Some(HookKind::OnL2Prompt),
        "prompt_selected" => Some(HookKind::OnPromptSelected),
        "radial_selected" => Some(HookKind::OnRadialSelected),
        "menu_action" => Some(HookKind::OnMenuAction),
        "custom_event" => Some(HookKind::OnCustomEvent),
        "witness_alert" => Some(HookKind::OnWitnessAlert),
        "pre_death" => Some(HookKind::OnPreDeath),
        "consequence_resolve" => Some(HookKind::OnConsequenceResolve),
        "handoff" => Some(HookKind::OnHandoff),
        "game_timer" => Some(HookKind::OnGameTimer),
        "hotkey" => Some(HookKind::OnHotkey),
        "tick_sim" => Some(HookKind::OnTickSim),
        "frame" => Some(HookKind::OnFrame),
        "garment_state_changed" => Some(HookKind::OnGarmentStateChanged),
        "approach_failed" => Some(HookKind::OnApproachFailed),
        "state_changed" => Some(HookKind::OnStateChanged),
        "region_changed" => Some(HookKind::OnRegionChanged),
        "time_skip" => Some(HookKind::OnTimeSkip),
        "console_command" => Some(HookKind::OnConsoleCommand),
        "scene_preparing" => Some(HookKind::OnScenePreparing),
        "scene_node_entering" => Some(HookKind::OnSceneNodeEntering),
        "outfit_changed" => Some(HookKind::OnOutfitChanged),
        "item_equipped" => Some(HookKind::OnItemEquipped),
        "entity_streamed_in" => Some(HookKind::OnEntityStreamedIn),
        "combat_state_changed" => Some(HookKind::OnCombatStateChanged),
        "actor_weapon_changed" => Some(HookKind::OnActorWeaponChanged),
        "fall_landed" => Some(HookKind::OnFallLanded),
        "ragdoll_changed" => Some(HookKind::OnRagdollChanged),
        "menu_open" => Some(HookKind::OnMenuOpen),
        "choice_resolved" => Some(HookKind::OnChoiceResolved),
        "qte_finished" => Some(HookKind::OnQteFinished),
        _ => None,
    }
}

fn resolve_sandboxed_mod_path(
    plugin_dir: &Path,
    subdir: &str,
    rel_path: &str,
    create_parents: bool,
) -> mlua::Result<PathBuf> {
    if rel_path.is_empty() || rel_path.contains('\0') || rel_path.len() > 256 {
        return Err(mlua::Error::RuntimeError(
            "mod file path must be non-empty and <= 256 bytes".into(),
        ));
    }
    let rel = Path::new(rel_path);
    if rel.is_absolute() {
        return Err(mlua::Error::RuntimeError(
            "absolute paths are disallowed in mod file I/O".into(),
        ));
    }
    for comp in rel.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(mlua::Error::RuntimeError(
                    "path traversal is disallowed in mod file I/O".into(),
                ));
            }
        }
    }
    let root = plugin_dir.join(subdir);
    if create_parents {
        fs::create_dir_all(&root).map_err(|e| {
            mlua::Error::RuntimeError(format!("failed to create mod subdir `{subdir}`: {e}"))
        })?;
    }
    let target = root.join(rel);
    if create_parents {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                mlua::Error::RuntimeError(format!("failed to create parent directory: {e}"))
            })?;
        }
    }
    if root.exists() {
        let canon_root = fs::canonicalize(&root).map_err(|e| {
            mlua::Error::RuntimeError(format!("failed to canonicalize mod subdir: {e}"))
        })?;
        let check_dir = if target.exists() {
            fs::canonicalize(&target).map_err(|e| {
                mlua::Error::RuntimeError(format!("failed to canonicalize mod path: {e}"))
            })?
        } else if let Some(parent) = target.parent() {
            if parent.exists() {
                fs::canonicalize(parent).map_err(|e| {
                    mlua::Error::RuntimeError(format!("failed to canonicalize parent: {e}"))
                })?
            } else {
                canon_root.clone()
            }
        } else {
            canon_root.clone()
        };
        if !check_dir.starts_with(&canon_root) {
            return Err(mlua::Error::RuntimeError(
                "mod file path escapes plugin directory".into(),
            ));
        }
    }
    Ok(target)
}

#[derive(Debug, Clone)]
enum TaskWaitState {
    Ready,
    WaitSec(f64),
    WaitEvent(u64),
}

struct SpawnedLuaTask {
    thread_key: RegistryKey,
    wait: TaskWaitState,
    started: bool,
}

#[derive(Debug, Default, Clone)]
struct HookFilter {
    topic_hash: Option<u64>,
    scene_hash: Option<u64>,
    actor_handle: Option<u64>,
}

impl HookFilter {
    fn matches(&self, ev: &HookEvent) -> bool {
        if let Some(t) = self.topic_hash {
            if ev.param_hash != t {
                return false;
            }
        }
        if let Some(s) = self.scene_hash {
            if ev.scene_handle != s {
                return false;
            }
        }
        if let Some(a) = self.actor_handle {
            if ev.actor_handle != a {
                return false;
            }
        }
        true
    }
}

struct LuaHookSubscription {
    filter: HookFilter,
    func_key: RegistryKey,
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
    payload: Option<HookPayloadData>,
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
        fields.add_field_method_get("payload", |lua, this| {
            this.check_epoch()?;
            let Some(ref data) = this.payload else {
                return Ok(mlua::Value::Nil);
            };
            if data.payload_utf8.is_empty() {
                return Ok(mlua::Value::Nil);
            }
            if let Ok(json_val) = serde_json::from_str::<serde_json::Value>(&data.payload_utf8) {
                json_to_lua_value(lua, &json_val, 0)
            } else {
                Ok(mlua::Value::String(lua.create_string(&data.payload_utf8)?))
            }
        });
        fields.add_field_method_get("extra_u64", |_, this| {
            this.check_epoch()?;
            Ok(this.payload.as_ref().map_or(0i64, |p| p.extra_u64 as i64))
        });
        fields.add_field_method_get("extra_f32", |_, this| {
            this.check_epoch()?;
            Ok(this.payload.as_ref().map_or(0.0f32, |p| p.extra_f32))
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
    in_export: Arc<AtomicBool>,
    active_tick: Arc<AtomicU64>,
    empty_query_state: Arc<HookQueryState>,
    query_state: Arc<Mutex<Arc<HookQueryState>>>,
    cold_query: Arc<Mutex<Option<Arc<dyn ColdQueryProvider>>>>,
    staged_aborts: Arc<Mutex<Vec<u64>>>,
    staged_triggers: Arc<Mutex<Vec<DeferredPluginAction>>>,
    staged_prompts: Arc<Mutex<Vec<InteractionPrompt>>>,
    staged_radial: Arc<Mutex<Vec<RadialMenuEntry>>>,
    staged_meters: Arc<Mutex<Vec<HudMeterEntry>>>,
    staged_menu_tabs: Arc<Mutex<Vec<MenuTab>>>,
    staged_menu_items: Arc<Mutex<Vec<MenuItem>>>,
    subscriptions: Arc<Mutex<BTreeMap<HookKind, Vec<LuaHookSubscription>>>>,
    exports: Arc<Mutex<BTreeMap<String, RegistryKey>>>,
    tasks: Arc<Mutex<Vec<SpawnedLuaTask>>>,
    raw_yield_key: RegistryKey,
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
            StdLib::TABLE | StdLib::STRING | StdLib::UTF8 | StdLib::MATH | StdLib::COROUTINE,
            LuaOptions::default(),
        )?;
        lua.set_memory_limit(memory_limit_bytes)?;

        // Privately build a pure-Lua `ctx` factory wrapping `coroutine.yield` for budgeted `backlot.spawn` tasks
        // BEFORE stripping the global `coroutine` table so scripts cannot create unmanaged coroutines.
        let globals = lua.globals();
        let raw_yield_fn: Function = globals.get::<Table>("coroutine")?.get("yield")?;
        let task_ctx_factory: Function = lua
            .load(
                r#"
                local _yield = ...
                return function()
                    return {
                        wait_sec = function(_, sec)
                            return _yield("wait_sec", sec)
                        end,
                        wait_event = function(_, topic)
                            return _yield("wait_event", topic)
                        end,
                    }
                end
                "#,
            )
            .set_mode(ChunkMode::Text)
            .set_name("@backlot_task_ctx")
            .call(raw_yield_fn)?;
        let raw_yield_key = lua.create_registry_value(task_ctx_factory)?;

        // Strip remaining dynamic-load, coroutine, GC, protected-call, warn, and C-pattern DoS vectors.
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
            // Safe O(N) literal string helpers (no regex / ReDoS backtracking).
            str_tbl.set(
                "split",
                lua.create_function(
                    |lua, (input, sep, max_splits): (String, String, Option<usize>)| {
                        let out = lua.create_table()?;
                        if sep.is_empty() {
                            out.set(1, input)?;
                            return Ok(out);
                        }
                        let limit = max_splits.unwrap_or(256).clamp(1, 1024);
                        for (idx, part) in input.splitn(limit, &sep).enumerate() {
                            out.set(idx + 1, part)?;
                        }
                        Ok(out)
                    },
                )?,
            )?;
            str_tbl.set(
                "trim",
                lua.create_function(|_, input: String| Ok(input.trim().to_string()))?,
            )?;
            str_tbl.set(
                "replace",
                lua.create_function(|_, (input, from, to): (String, String, String)| {
                    if from.is_empty() {
                        return Ok(input);
                    }
                    if input.len() > MAX_STRING_REPLACE_BYTES
                        || to.len() > MAX_STRING_REPLACE_BYTES
                    {
                        return Err(mlua::Error::RuntimeError(
                            "string.replace input exceeds size limit".into(),
                        ));
                    }
                    let count = input.matches(&from).count();
                    let out_len = input
                        .len()
                        .saturating_sub(count.saturating_mul(from.len()))
                        .saturating_add(count.saturating_mul(to.len()));
                    if out_len > MAX_STRING_REPLACE_BYTES {
                        return Err(mlua::Error::RuntimeError(
                            "string.replace output exceeds size limit".into(),
                        ));
                    }
                    Ok(input.replace(&from, &to))
                })?,
            )?;
            str_tbl.set(
                "starts_with",
                lua.create_function(|_, (input, prefix): (String, String)| {
                    Ok(input.starts_with(&prefix))
                })?,
            )?;
            str_tbl.set(
                "ends_with",
                lua.create_function(|_, (input, suffix): (String, String)| {
                    Ok(input.ends_with(&suffix))
                })?,
            )?;
        }

        let hook_counter = Arc::new(AtomicU64::new(0));
        let hook_budget = Arc::new(AtomicU64::new(DROP_INSTRUCTION_BUDGET));
        let hook_tripped = Arc::new(AtomicBool::new(false));
        let in_export = Arc::new(AtomicBool::new(false));
        let active_tick = Arc::new(AtomicU64::new(u64::MAX));
        let empty_query_state = Arc::new(HookQueryState::default());
        let query_state = Arc::new(Mutex::new(Arc::clone(&empty_query_state)));
        let cold_query: Arc<Mutex<Option<Arc<dyn ColdQueryProvider>>>> =
            Arc::new(Mutex::new(None));
        let config = Arc::new(config);
        let staged_aborts = Arc::new(Mutex::new(Vec::new()));
        let staged_triggers = Arc::new(Mutex::new(Vec::new()));
        let staged_prompts = Arc::new(Mutex::new(Vec::<InteractionPrompt>::new()));
        let staged_radial = Arc::new(Mutex::new(Vec::<RadialMenuEntry>::new()));
        let staged_meters = Arc::new(Mutex::new(Vec::<HudMeterEntry>::new()));
        let staged_menu_tabs = Arc::new(Mutex::new(Vec::<MenuTab>::new()));
        let staged_menu_items = Arc::new(Mutex::new(Vec::<MenuItem>::new()));
        let subscriptions: Arc<Mutex<BTreeMap<HookKind, Vec<LuaHookSubscription>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let exports: Arc<Mutex<BTreeMap<String, RegistryKey>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let tasks: Arc<Mutex<Vec<SpawnedLuaTask>>> = Arc::new(Mutex::new(Vec::new()));
        let active_imports = Arc::new(Mutex::new(BTreeSet::<PathBuf>::new()));
        let mod_io_dir = plugin_dir.clone();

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
                move |_, (scene_id_str, actors_val, anchor_or_opts): (String, mlua::Value, Option<mlua::Value>)| {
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
                    let scene_hash = hash_canonical_str(&scene_id_str);
                    let mut guard = triggers_ref.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged trigger limit exceeded".into(),
                        ));
                    }
                    match anchor_or_opts {
                        Some(mlua::Value::Table(opts)) => {
                            let anchor_hash = match opts.get::<Option<String>>("anchor")? {
                                Some(ref s) if !s.is_empty() => {
                                    validate_key_len(s, "anchor")?;
                                    hash_canonical_str(s)
                                }
                                _ => 0,
                            };
                            let auto_sort_roles = opts
                                .get::<Option<bool>>("auto_sort_roles")?
                                .unwrap_or(false);
                            let start_node = opts
                                .get::<Option<String>>("start_node")?
                                .filter(|s| !s.is_empty());
                            guard.push(DeferredPluginAction::TriggerSceneWithOptions {
                                scene_hash,
                                actor_handles,
                                anchor_hash,
                                auto_sort_roles,
                                start_node,
                            });
                        }
                        Some(mlua::Value::String(s)) => {
                            let s_str = s.to_str()?;
                            let anchor_hash = if s_str.is_empty() {
                                0
                            } else {
                                validate_key_len(&s_str, "anchor")?;
                                hash_canonical_str(&s_str)
                            };
                            guard.push(DeferredPluginAction::TriggerSceneMulti {
                                scene_hash,
                                actor_handles,
                                anchor_hash,
                            });
                        }
                        _ => {
                            guard.push(DeferredPluginAction::TriggerSceneMulti {
                                scene_hash,
                                actor_handles,
                                anchor_hash: 0,
                            });
                        }
                    }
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
                let model_hash = qs.actor_models.get(&handle).copied().unwrap_or(0);
                tbl.set("model_hash", model_hash as i64)?;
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
                    let model_hash = qs
                        .actor_models
                        .get(&snap.actor_handle)
                        .copied()
                        .unwrap_or(0);
                    row.set("model_hash", model_hash as i64)?;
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
                    let topic_hash = hash_canonical_str(&topic_str);
                    let actor_handle = actor_opt.unwrap_or(0) as u64;
                    let mut guard = st_emit.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    match payload_opt {
                        Some(mlua::Value::Table(tbl)) => {
                            let json_val = lua_value_to_json(&mlua::Value::Table(tbl), 0)?;
                            let payload_json = serde_json::to_string(&json_val).map_err(|e| {
                                mlua::Error::RuntimeError(format!("payload JSON error: {e}"))
                            })?;
                            if payload_json.len() > 16 * 1024 {
                                return Err(mlua::Error::RuntimeError(
                                    "event payload exceeds 16 KiB limit".into(),
                                ));
                            }
                            guard.push(DeferredPluginAction::EmitStructuredEvent {
                                sender_hash: plugin_id_hash,
                                topic: topic_str,
                                topic_hash,
                                actor_handle,
                                payload_json,
                            });
                        }
                        Some(mlua::Value::String(s)) => {
                            let s_ref = s.to_str()?;
                            validate_key_len(&s_ref, "payload")?;
                            guard.push(DeferredPluginAction::EmitCustomEvent {
                                sender_hash: plugin_id_hash,
                                topic_hash,
                                actor_handle,
                                payload_hash: hash_canonical_str(&s_ref),
                            });
                        }
                        Some(mlua::Value::Integer(n)) => {
                            guard.push(DeferredPluginAction::EmitCustomEvent {
                                sender_hash: plugin_id_hash,
                                topic_hash,
                                actor_handle,
                                payload_hash: n as u64,
                            });
                        }
                        _ => {
                            guard.push(DeferredPluginAction::EmitCustomEvent {
                                sender_hash: plugin_id_hash,
                                topic_hash,
                                actor_handle,
                                payload_hash: 0,
                            });
                        }
                    }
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
                        emergency_mask: mask_opt.unwrap_or(0b111),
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
                      (action_id, label, vk_or_chord, modifiers_opt, allow_conflict_opt): (
                    String,
                    String,
                    mlua::Value,
                    Option<Vec<String>>,
                    Option<bool>,
                )| {
                    if action_id.is_empty() || label.is_empty() {
                        return Ok(false);
                    }
                    let (vk_code, parsed_mods) = match vk_or_chord {
                        mlua::Value::Integer(n) if n > 0 => (n as u32, 0u32),
                        mlua::Value::String(s) => {
                            let Some(chord) = backlot_menu::KeyChord::parse(&s.to_str()?) else {
                                return Ok(false);
                            };
                            (chord.vk_code, chord.modifiers)
                        }
                        _ => return Ok(false),
                    };
                    let mut guard = st_hotkey.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    let extra_mods = modifiers_opt
                        .as_deref()
                        .map(backlot_menu::KeyModifiers::from_names)
                        .unwrap_or(backlot_menu::KeyModifiers::NONE);
                    guard.push(DeferredPluginAction::RegisterHotkey {
                        owner_id: plugin_id_hash,
                        owner_name: format!("lua:{plugin_id_hash:#x}"),
                        action_id_hash: hash_canonical_str(&action_id),
                        label,
                        vk_code,
                        modifiers: parsed_mods | extra_mods.bits(),
                        allow_conflict: allow_conflict_opt.unwrap_or(false),
                    });
                    Ok(true)
                },
            )?,
        )?;

        // --- Live World Time-of-Day, Economy, Reputation, Subtitles, Follow & Named Anim APIs ---
        let qs_tod = Arc::clone(&query_state);
        host.set(
            "get_time_of_day",
            lua.create_function(move |lua, ()| {
                let qs = qs_tod
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                let sec = qs.time_of_day_sec % 86_400;
                let tbl = lua.create_table()?;
                tbl.set("time_of_day_sec", sec as i64)?;
                tbl.set("hour", (sec / 3600) as i64)?;
                tbl.set("minute", ((sec % 3600) / 60) as i64)?;
                tbl.set("second", (sec % 60) as i64)?;
                Ok(tbl)
            })?,
        )?;

        let qs_cash = Arc::clone(&query_state);
        host.set(
            "get_player_cash",
            lua.create_function(move |_, ()| {
                let qs = qs_cash
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.player_cash_cents)
            })?,
        )?;

        let st_cash = Arc::clone(&staged_triggers);
        host.set(
            "adjust_player_cash",
            lua.create_function(move |_, delta_cents: i32| {
                if delta_cents == 0 {
                    return Ok(true);
                }
                let mut guard = st_cash.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::AdjustPlayerCash { delta_cents });
                Ok(true)
            })?,
        )?;

        let qs_rep = Arc::clone(&query_state);
        host.set(
            "get_world_reputation",
            lua.create_function(move |_, ()| {
                let qs = qs_rep
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.world_reputation as i64)
            })?,
        )?;

        let st_rep = Arc::clone(&staged_triggers);
        host.set(
            "adjust_world_reputation",
            lua.create_function(move |_, delta: i32| {
                if delta == 0 {
                    return Ok(true);
                }
                let mut guard = st_rep.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::AdjustWorldReputation { delta });
                Ok(true)
            })?,
        )?;

        let st_sub = Arc::clone(&staged_triggers);
        host.set(
            "show_subtitle",
            lua.create_function(move |_, (text, duration_opt): (String, Option<u32>)| {
                if text.is_empty() || text.len() > 256 {
                    return Ok(false);
                }
                let mut guard = st_sub.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::ShowSubtitle {
                    text,
                    duration_ms: duration_opt.unwrap_or(4000).clamp(500, 30_000),
                });
                Ok(true)
            })?,
        )?;

        let st_follow = Arc::clone(&staged_triggers);
        host.set(
            "set_actor_follow",
            lua.create_function(
                move |_,
                      (actor_handle, target_handle, speed_opt, stop_dist_opt): (
                    i64,
                    i64,
                    Option<f32>,
                    Option<f32>,
                )| {
                    if actor_handle == 0 || target_handle == 0 {
                        return Ok(false);
                    }
                    let speed = speed_opt.unwrap_or(1.0);
                    let stop_dist_m = stop_dist_opt.unwrap_or(2.0);
                    if !speed.is_finite() || !stop_dist_m.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_follow.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetActorFollow {
                        actor_handle: actor_handle as u64,
                        target_handle: target_handle as u64,
                        speed: speed.clamp(0.2, 3.0),
                        stop_dist_m: stop_dist_m.clamp(0.5, 25.0),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_goto = Arc::clone(&staged_triggers);
        host.set(
            "task_go_to_coord",
            lua.create_function(
                move |_, (actor_handle, x, y, z, speed_opt): (i64, f32, f32, f32, Option<f32>)| {
                    if actor_handle == 0 || !x.is_finite() || !y.is_finite() || !z.is_finite() {
                        return Ok(false);
                    }
                    let speed = speed_opt.unwrap_or(1.0);
                    if !speed.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_goto.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::TaskGoToCoord {
                        actor_handle: actor_handle as u64,
                        x,
                        y,
                        z,
                        speed: speed.clamp(0.2, 3.0),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_clear = Arc::clone(&staged_triggers);
        host.set(
            "clear_actor_tasks",
            lua.create_function(move |_, actor_handle: i64| {
                if actor_handle == 0 {
                    return Ok(false);
                }
                let mut guard = st_clear.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::ClearActorTasks {
                    actor_handle: actor_handle as u64,
                });
                Ok(true)
            })?,
        )?;

        let st_anim = Arc::clone(&staged_triggers);
        host.set(
            "play_anim",
            lua.create_function(
                move |_,
                      (actor_handle, anim_dict, anim_clip, duration_opt, flags_opt): (
                    i64,
                    String,
                    String,
                    Option<i32>,
                    Option<i32>,
                )| {
                    if actor_handle == 0
                        || anim_dict.is_empty()
                        || anim_clip.is_empty()
                        || anim_dict.len() > 256
                        || anim_clip.len() > 256
                    {
                        return Ok(false);
                    }
                    let mut guard = st_anim.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::PlayNamedAnim {
                        actor_handle: actor_handle as u64,
                        anim_dict,
                        anim_clip,
                        duration_ms: duration_opt.unwrap_or(-1),
                        flags: flags_opt.unwrap_or(1),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_restore = Arc::clone(&staged_triggers);
        host.set(
            "restore_outfit",
            lua.create_function(move |_, actor_handle: i64| {
                if actor_handle == 0 {
                    return Ok(false);
                }
                let mut guard = st_restore.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::RestoreActorOutfit {
                    actor_handle: actor_handle as u64,
                });
                Ok(true)
            })?,
        )?;

        let st_paired = Arc::clone(&staged_triggers);
        host.set(
            "play_paired_anim",
            lua.create_function(
                move |_,
                      (actor_a, actor_b, anim_dict, clip_a, clip_b, opts): (
                    i64,
                    i64,
                    String,
                    String,
                    String,
                    Option<Table>,
                )| {
                    if actor_a == 0
                        || actor_b == 0
                        || anim_dict.is_empty()
                        || clip_a.is_empty()
                        || clip_b.is_empty()
                        || anim_dict.len() > 256
                        || clip_a.len() > 256
                        || clip_b.len() > 256
                    {
                        return Ok(false);
                    }
                    let mut playlist: Option<String> = None;
                    let mut slot_a: Option<String> = None;
                    let mut slot_b: Option<String> = None;
                    let mut offset_xyz = [0.0f32; 3];
                    let mut heading_offset_deg = 0.0f32;
                    let mut disable_collision = true;
                    if let Some(tbl) = opts {
                        if let Ok(Some(s)) = tbl.get::<Option<String>>("playlist") {
                            if !s.is_empty() && s.len() <= 128 {
                                playlist = Some(s);
                            }
                        }
                        if let Ok(Some(s)) = tbl.get::<Option<String>>("slot_a") {
                            if !s.is_empty() && s.len() <= 128 {
                                slot_a = Some(s);
                            }
                        }
                        if let Ok(Some(s)) = tbl.get::<Option<String>>("slot_b") {
                            if !s.is_empty() && s.len() <= 128 {
                                slot_b = Some(s);
                            }
                        }
                        if let Ok(Some(v)) = tbl.get::<Option<f32>>("offset_x") {
                            if v.is_finite() {
                                offset_xyz[0] = v;
                            }
                        }
                        if let Ok(Some(v)) = tbl.get::<Option<f32>>("offset_y") {
                            if v.is_finite() {
                                offset_xyz[1] = v;
                            }
                        }
                        if let Ok(Some(v)) = tbl.get::<Option<f32>>("offset_z") {
                            if v.is_finite() {
                                offset_xyz[2] = v;
                            }
                        }
                        if let Ok(Some(v)) = tbl.get::<Option<f32>>("heading_offset_deg") {
                            if v.is_finite() {
                                heading_offset_deg = v;
                            }
                        }
                        if let Ok(Some(b)) = tbl.get::<Option<bool>>("disable_collision") {
                            disable_collision = b;
                        }
                    }
                    let mut guard = st_paired.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::PlayPairedAnim {
                        actor_a: actor_a as u64,
                        actor_b: actor_b as u64,
                        anim_dict,
                        clip_a,
                        clip_b,
                        playlist,
                        slot_a,
                        slot_b,
                        offset_xyz,
                        heading_offset_deg,
                        disable_collision,
                    });
                    Ok(true)
                },
            )?,
        )?;

        // --- Stage 10C Sprint A: StateBag, ChannelArbiter, GameplayTag, Cold Pull Queries, RPC & Ergonomics ---
        let cq_state_get = Arc::clone(&cold_query);
        let owner_state_get = plugin_name.clone();
        host.set(
            "state_get",
            lua.create_function(
                move |lua, (target_kind, target_id_opt, key): (String, Option<i64>, String)| {
                    if key.is_empty() {
                        return Ok(mlua::Value::Nil);
                    }
                    validate_key_len(&key, "state key")?;
                    let Some(target) = parse_state_target(&target_kind, target_id_opt, plugin_id_hash)
                    else {
                        return Ok(mlua::Value::Nil);
                    };
                    let cq = cq_state_get
                        .lock()
                        .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                    let Some(provider) = cq.as_ref() else {
                        return Ok(mlua::Value::Nil);
                    };
                    let Some(val) = provider.state_get(target, &key, &owner_state_get) else {
                        return Ok(mlua::Value::Nil);
                    };
                    Ok(match val {
                        StateValue::Null => mlua::Value::Nil,
                        StateValue::Bool(b) => mlua::Value::Boolean(b),
                        StateValue::Int(i) => mlua::Value::Integer(i),
                        StateValue::Float(f) => mlua::Value::Number(f),
                        StateValue::String(s) => mlua::Value::String(lua.create_string(&s)?),
                    })
                },
            )?,
        )?;

        let st_state_set = Arc::clone(&staged_triggers);
        let owner_state_set = plugin_name.clone();
        host.set(
            "state_set",
            lua.create_function(
                move |_,
                      (target_kind, target_id_opt, key, val, opts_opt): (
                    String,
                    Option<i64>,
                    String,
                    mlua::Value,
                    Option<Table>,
                )| {
                    if key.is_empty() || key.len() > 128 {
                        return Ok(false);
                    }
                    let Some(target) = parse_state_target(&target_kind, target_id_opt, plugin_id_hash)
                    else {
                        return Ok(false);
                    };
                    let state_val = match val {
                        mlua::Value::Nil => StateValue::Null,
                        mlua::Value::Boolean(b) => StateValue::Bool(b),
                        mlua::Value::Integer(i) => StateValue::Int(i),
                        mlua::Value::Number(f) => {
                            if !f.is_finite() {
                                return Ok(false);
                            }
                            StateValue::Float(f)
                        }
                        mlua::Value::String(s) => {
                            let st = s.to_str()?.to_string();
                            if st.len() > 4096 {
                                return Ok(false);
                            }
                            StateValue::String(st)
                        }
                        _ => return Ok(false),
                    };
                    let mut options = StateSetOptions::default();
                    if let Some(opts) = opts_opt {
                        if let Ok(Some(p)) = opts.get::<Option<bool>>("persist") {
                            options.persist = p;
                        }
                        if let Ok(Some(sh)) = opts.get::<Option<bool>>("shared") {
                            options.shared = sh;
                        }
                        if let Ok(Some(ttl)) = opts.get::<Option<f64>>("ttl_sec") {
                            if !ttl.is_finite() || ttl <= 0.0 {
                                return Ok(false);
                            }
                            options.ttl_sec = Some(ttl);
                        }
                    }
                    let mut guard = st_state_set.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::StateSet {
                        target,
                        key,
                        value: state_val,
                        owner: owner_state_set.clone(),
                        options,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_acq_ch = Arc::clone(&staged_triggers);
        let owner_acq_ch = plugin_name.clone();
        host.set(
            "acquire_channel",
            lua.create_function(
                move |_,
                      (actor_handle, channel_val, key, value_val, ttl_opt): (
                    i64,
                    mlua::Value,
                    String,
                    mlua::Value,
                    Option<f32>,
                )| {
                    if key.is_empty() || key.len() > 128 {
                        return Ok(false);
                    }
                    let Some(channel_id) = parse_channel_id(&channel_val)? else {
                        return Ok(false);
                    };
                    if ttl_opt.is_some_and(|t| !t.is_finite() || t <= 0.0) {
                        return Ok(false);
                    }
                    let (mask, scalar, flag, ttl_sec, emergency_mask) = match value_val {
                        mlua::Value::Boolean(b) => (u64::from(b), None, Some(b), ttl_opt, 0u32),
                        mlua::Value::Integer(i) => (i as u64, Some(i as f32), Some(i != 0), ttl_opt, 0u32),
                        mlua::Value::Number(f) => {
                            if !f.is_finite() {
                                return Ok(false);
                            }
                            (f as u64, Some(f as f32), Some(f != 0.0), ttl_opt, 0u32)
                        }
                        mlua::Value::Table(tbl) => {
                            let m = tbl.get::<Option<i64>>("mask")?.unwrap_or(0) as u64;
                            let sc = tbl.get::<Option<f32>>("scalar")?;
                            if sc.is_some_and(|v| !v.is_finite()) {
                                return Ok(false);
                            }
                            let fl = tbl.get::<Option<bool>>("flag")?;
                            let ttl = tbl.get::<Option<f32>>("ttl_sec")?.or(ttl_opt);
                            if ttl.is_some_and(|t| !t.is_finite() || t <= 0.0) {
                                return Ok(false);
                            }
                            let em = tbl.get::<Option<u32>>("emergency_mask")?.unwrap_or(0);
                            (m, sc, fl, ttl, em)
                        }
                        _ => return Ok(false),
                    };
                    let mut guard = st_acq_ch.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::AcquireChannel {
                        actor_handle: actor_handle as u64,
                        channel_id,
                        owner: owner_acq_ch.clone(),
                        key,
                        mask,
                        scalar,
                        flag,
                        ttl_sec,
                        emergency_mask,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_rel_ch = Arc::clone(&staged_triggers);
        let owner_rel_ch = plugin_name.clone();
        host.set(
            "release_channel",
            lua.create_function(
                move |_, (actor_handle, channel_val, key): (i64, mlua::Value, String)| {
                    if key.is_empty() || key.len() > 128 {
                        return Ok(false);
                    }
                    let Some(channel_id) = parse_channel_id(&channel_val)? else {
                        return Ok(false);
                    };
                    let mut guard = st_rel_ch.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::ReleaseChannel {
                        actor_handle: actor_handle as u64,
                        channel_id,
                        owner: owner_rel_ch.clone(),
                        key,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cq_ch = Arc::clone(&cold_query);
        host.set(
            "query_channel",
            lua.create_function(move |lua, (actor_handle, channel_val): (i64, mlua::Value)| {
                let Some(channel_id) = parse_channel_id(&channel_val)? else {
                    return Ok(mlua::Value::Nil);
                };
                let cq = cq_ch
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let snap = cq
                    .as_ref()
                    .map(|p| p.query_channel(actor_handle as u64, channel_id))
                    .unwrap_or_default();
                let tbl = lua.create_table()?;
                tbl.set("mask", snap.mask as i64)?;
                tbl.set("scalar", snap.scalar)?;
                tbl.set("flag", snap.flag)?;
                tbl.set("owner_count", snap.owner_count)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let cq_tag = Arc::clone(&cold_query);
        let qs_tag = Arc::clone(&query_state);
        host.set(
            "has_tag",
            lua.create_function(move |_, (actor_handle, prefix): (i64, String)| {
                let h = actor_handle as u64;
                if h == 0 || prefix.is_empty() {
                    return Ok(false);
                }
                if let Ok(cq) = cq_tag.lock() {
                    if let Some(provider) = cq.as_ref() {
                        if provider.has_tag_prefix(h, &prefix) {
                            return Ok(true);
                        }
                    }
                }
                let Some(needle) = GameplayTag::parse(&prefix) else {
                    return Ok(false);
                };
                let qs = qs_tag
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs.entity_tags.get(&h).is_some_and(|list| {
                    list.iter().any(|entry| {
                        GameplayTag::parse(&entry.tag)
                            .is_some_and(|parsed| parsed.matches_prefix(&needle))
                    })
                }))
            })?,
        )?;

        let st_add_gtag = Arc::clone(&staged_triggers);
        host.set(
            "add_tag",
            lua.create_function(
                move |_, (actor_handle, tag, duration_opt): (i64, String, Option<f64>)| {
                    if actor_handle == 0 || tag.is_empty() {
                        return Ok(false);
                    }
                    if duration_opt.is_some_and(|d| !d.is_finite() || d <= 0.0) {
                        return Ok(false);
                    }
                    let Some(parsed) = GameplayTag::parse(&tag) else {
                        return Ok(false);
                    };
                    let mut guard = st_add_gtag.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::AddStatusTag {
                        actor_handle: actor_handle as u64,
                        tag: parsed.as_str().to_string(),
                        duration_sec: duration_opt,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_rem_gtag = Arc::clone(&staged_triggers);
        host.set(
            "remove_tag",
            lua.create_function(move |_, (actor_handle, tag): (i64, String)| {
                if actor_handle == 0 || tag.is_empty() {
                    return Ok(false);
                }
                let Some(parsed) = GameplayTag::parse(&tag) else {
                    return Ok(false);
                };
                let mut guard = st_rem_gtag.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError(
                        "staged action limit exceeded".into(),
                    ));
                }
                guard.push(DeferredPluginAction::RemoveStatusTag {
                    actor_handle: actor_handle as u64,
                    tag: parsed.as_str().to_string(),
                });
                Ok(true)
            })?,
        )?;

        let cq_zone = Arc::clone(&cold_query);
        host.set(
            "is_body_zone_exposed",
            lua.create_function(move |_, (actor_handle, zone_tag): (i64, String)| {
                let h = actor_handle as u64;
                if h == 0 || zone_tag.is_empty() {
                    return Ok(false);
                }
                let cq = cq_zone
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                Ok(cq
                    .as_ref()
                    .is_some_and(|p| p.is_body_zone_exposed(h, &zone_tag)))
            })?,
        )?;

        let cq_ident = Arc::clone(&cold_query);
        host.set(
            "get_actor_identity",
            lua.create_function(move |lua, actor_handle: i64| {
                let h = actor_handle as u64;
                if h == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let cq = cq_ident
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let Some(id) = cq.as_ref().and_then(|p| p.get_actor_identity(h)) else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("display_name", id.display_name)?;
                tbl.set("model_hash", id.model_hash as i64)?;
                tbl.set("body_type", id.body_type)?;
                tbl.set("species", id.species)?;
                tbl.set("rig_profile", id.rig_profile)?;
                tbl.set("posture", id.posture)?;
                tbl.set("is_companion", id.is_companion)?;
                tbl.set("is_law_enforcement", id.is_law_enforcement)?;
                tbl.set("heading_yaw_rad", id.heading_yaw_rad)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let cq_comp = Arc::clone(&cold_query);
        host.set(
            "get_player_companions",
            lua.create_function(move |lua, ()| {
                let out = lua.create_table()?;
                let cq = cq_comp
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, h) in provider.get_player_companions().into_iter().enumerate() {
                        out.set(idx + 1, h as i64)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let cq_tracked = Arc::clone(&cold_query);
        host.set(
            "list_tracked_actors",
            lua.create_function(move |lua, ()| {
                let out = lua.create_table()?;
                let cq = cq_tracked
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, h) in provider.list_tracked_actors().into_iter().enumerate() {
                        out.set(idx + 1, h as i64)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let cq_rel = Arc::clone(&cold_query);
        host.set(
            "get_relationship",
            lua.create_function(move |lua, (actor_a, actor_b): (i64, i64)| {
                if actor_a == 0 || actor_b == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let cq = cq_rel
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let Some(rel) = cq
                    .as_ref()
                    .and_then(|p| p.get_relationship(actor_a as u64, actor_b as u64))
                else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("affinity", rel.affinity)?;
                tbl.set("trust", rel.trust)?;
                tbl.set("tension", rel.tension)?;
                tbl.set("interaction_count", rel.interaction_count)?;
                tbl.set("last_interaction_tick", rel.last_interaction_tick as i64)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let st_rel = Arc::clone(&staged_triggers);
        host.set(
            "adjust_relationship",
            lua.create_function(
                move |_,
                      (actor_a, actor_b, affinity_delta, trust_opt, tension_opt): (
                    i64,
                    i64,
                    f32,
                    Option<f32>,
                    Option<f32>,
                )| {
                    let trust_delta = trust_opt.unwrap_or(0.0);
                    let tension_delta = tension_opt.unwrap_or(0.0);
                    if actor_a == 0
                        || actor_b == 0
                        || !affinity_delta.is_finite()
                        || !trust_delta.is_finite()
                        || !tension_delta.is_finite()
                    {
                        return Ok(false);
                    }
                    let mut guard = st_rel.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::AdjustRelationship {
                        actor_a: actor_a as u64,
                        actor_b: actor_b as u64,
                        affinity_delta,
                        trust_delta,
                        tension_delta,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cq_rumors = Arc::clone(&cold_query);
        host.set(
            "get_district_rumors",
            lua.create_function(move |lua, district_val: mlua::Value| {
                let district_hash = match district_val {
                    mlua::Value::Integer(i) => i as u64,
                    mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                    _ => 0,
                };
                let out = lua.create_table()?;
                if district_hash == 0 {
                    return Ok(out);
                }
                let cq = cq_rumors
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, r) in provider.get_district_rumors(district_hash).into_iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("kind", r.kind)?;
                        row.set("actor_handle", r.actor_handle as i64)?;
                        row.set("intensity", r.intensity)?;
                        row.set("tick", r.tick as i64)?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let st_rumor = Arc::clone(&staged_triggers);
        host.set(
            "record_rumor",
            lua.create_function(
                move |_,
                      (district_val, actor_handle, kind, intensity_opt): (
                    mlua::Value,
                    i64,
                    String,
                    Option<f32>,
                )| {
                    let district_hash = match district_val {
                        mlua::Value::Integer(i) => i as u64,
                        mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                        _ => 0,
                    };
                    let intensity = intensity_opt.unwrap_or(1.0);
                    if district_hash == 0
                        || kind.is_empty()
                        || kind.len() > 128
                        || !intensity.is_finite()
                        || intensity <= 0.0
                    {
                        return Ok(false);
                    }
                    let mut guard = st_rumor.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::RecordRumor {
                        district_hash,
                        actor_handle: actor_handle as u64,
                        kind,
                        intensity,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_stat_mod = Arc::clone(&staged_triggers);
        host.set(
            "set_stat_modifier",
            lua.create_function(
                move |_,
                      (actor_handle, stat_key, mod_key, op_val, value, ttl_opt): (
                    i64,
                    String,
                    String,
                    mlua::Value,
                    f32,
                    Option<f64>,
                )| {
                    if actor_handle == 0
                        || stat_key.is_empty()
                        || mod_key.is_empty()
                        || !value.is_finite()
                        || ttl_opt.is_some_and(|t| !t.is_finite() || t <= 0.0)
                    {
                        return Ok(false);
                    }
                    let op = match op_val {
                        mlua::Value::Integer(i) if (0..=2).contains(&i) => i as u8,
                        mlua::Value::String(s) => match s.to_str()?.trim().to_ascii_lowercase().as_str() {
                            "add" => 0,
                            "mul" | "multiply" => 1,
                            "override" | "set" => 2,
                            _ => return Ok(false),
                        },
                        _ => return Ok(false),
                    };
                    let mut guard = st_stat_mod.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::SetStatModifier {
                        actor_handle: actor_handle as u64,
                        stat_key,
                        mod_key,
                        op,
                        value,
                        ttl_sec: ttl_opt,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_clear_stat = Arc::clone(&staged_triggers);
        host.set(
            "clear_stat_modifier",
            lua.create_function(
                move |_, (actor_handle, stat_key, mod_key): (i64, String, String)| {
                    if actor_handle == 0 || stat_key.is_empty() || mod_key.is_empty() {
                        return Ok(false);
                    }
                    let mut guard = st_clear_stat.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::ClearStatModifier {
                        actor_handle: actor_handle as u64,
                        stat_key,
                        mod_key,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cq_stat = Arc::clone(&cold_query);
        host.set(
            "get_effective_stat",
            lua.create_function(
                move |_, (actor_handle, stat_key, base_opt): (i64, String, Option<f32>)| {
                    let base = base_opt.unwrap_or(1.0);
                    if actor_handle == 0 || stat_key.is_empty() {
                        return Ok(base);
                    }
                    let cq = cq_stat
                        .lock()
                        .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                    Ok(cq
                        .as_ref()
                        .map_or(base, |p| p.get_effective_stat(actor_handle as u64, &stat_key, base)))
                },
            )?,
        )?;

        let st_clock_adv = Arc::clone(&staged_triggers);
        host.set(
            "advance_game_clock",
            lua.create_function(move |_, delta_sec: f64| {
                if !delta_sec.is_finite() || delta_sec <= 0.0 {
                    return Ok(false);
                }
                let mut guard = st_clock_adv.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError(
                        "staged action limit exceeded".into(),
                    ));
                }
                guard.push(DeferredPluginAction::AdvanceGameClock { delta_sec });
                Ok(true)
            })?,
        )?;

        let st_conseq = Arc::clone(&staged_triggers);
        host.set(
            "resolve_consequences",
            lua.create_function(
                move |_, (target_actor, category_opt): (i64, Option<mlua::Value>)| {
                    if target_actor == 0 {
                        return Ok(false);
                    }
                    let category_hash = match category_opt {
                        Some(mlua::Value::Integer(i)) => i as u64,
                        Some(mlua::Value::String(s)) => hash_optional_key(&s.to_str()?),
                        _ => 0,
                    };
                    let mut guard = st_conseq.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError(
                            "staged action limit exceeded".into(),
                        ));
                    }
                    guard.push(DeferredPluginAction::ResolveConsequences {
                        target_actor: target_actor as u64,
                        category_hash,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cq_plugin_loaded = Arc::clone(&cold_query);
        host.set(
            "is_plugin_loaded",
            lua.create_function(move |_, plugin_id: String| {
                if plugin_id.is_empty() {
                    return Ok(false);
                }
                let cq = cq_plugin_loaded
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                Ok(cq.as_ref().is_some_and(|p| p.is_plugin_loaded(&plugin_id)))
            })?,
        )?;

        let cq_pack_loaded = Arc::clone(&cold_query);
        host.set(
            "is_pack_loaded",
            lua.create_function(move |_, pack_id: String| {
                if pack_id.is_empty() {
                    return Ok(false);
                }
                let cq = cq_pack_loaded
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                Ok(cq.as_ref().is_some_and(|p| p.is_pack_loaded(&pack_id)))
            })?,
        )?;

        // Safe `host.try_call(fn, ...)`: catches ordinary Lua errors while ALWAYS re-raising
        // budget-exceeded and memory-limit errors.
        let tripped_try = Arc::clone(&hook_tripped);
        host.set(
            "try_call",
            lua.create_function(move |lua, (func, args): (Function, MultiValue)| {
                match func.call::<mlua::Value>(args) {
                    Ok(val) => {
                        let mut out = MultiValue::new();
                        out.push_back(mlua::Value::Boolean(true));
                        out.push_back(val);
                        Ok(out)
                    }
                    Err(err) => {
                        if tripped_try.load(Ordering::Acquire)
                            || matches!(err, mlua::Error::MemoryError(_))
                            || err.to_string().contains("LUA_BUDGET_EXCEEDED")
                        {
                            return Err(err);
                        }
                        let mut out = MultiValue::new();
                        out.push_back(mlua::Value::Boolean(false));
                        out.push_back(mlua::Value::String(lua.create_string(err.to_string())?));
                        Ok(out)
                    }
                }
            })?,
        )?;

        // Filtered hook subscription: `host.on(hook_name, fn)` or `host.on(hook_name, filter_tbl, fn)`
        let subs_ref = Arc::clone(&subscriptions);
        host.set(
            "on",
            lua.create_function(
                move |lua, (hook_name, arg2, arg3): (String, mlua::Value, Option<Function>)| {
                    let Some(kind) = parse_hook_kind_name(&hook_name) else {
                        return Ok(false);
                    };
                    let (filter, func) = match (arg2, arg3) {
                        (mlua::Value::Function(f), None) => (HookFilter::default(), f),
                        (mlua::Value::Table(tbl), Some(f)) => {
                            let mut flt = HookFilter::default();
                            if let Ok(Some(topic_val)) = tbl.get::<Option<mlua::Value>>("topic") {
                                match topic_val {
                                    mlua::Value::String(s) => {
                                        flt.topic_hash = Some(hash_canonical_str(&s.to_str()?));
                                    }
                                    mlua::Value::Integer(i) => flt.topic_hash = Some(i as u64),
                                    _ => {}
                                }
                            }
                            if let Ok(Some(sc)) = tbl.get::<Option<i64>>("scene_hash") {
                                flt.scene_hash = Some(sc as u64);
                            }
                            if let Ok(Some(act)) = tbl.get::<Option<i64>>("actor") {
                                flt.actor_handle = Some(act as u64);
                            }
                            (flt, f)
                        }
                        _ => return Ok(false),
                    };
                    let func_key = lua.create_registry_value(func)?;
                    let mut guard = subs_ref.lock().map_err(|_| {
                        mlua::Error::RuntimeError("subscriptions lock poisoned".into())
                    })?;
                    let list = guard.entry(kind).or_default();
                    if list.len() >= MAX_SUBSCRIPTIONS_PER_HOOK {
                        return Err(mlua::Error::RuntimeError(
                            "maximum subscriptions per hook exceeded".into(),
                        ));
                    }
                    list.push(LuaHookSubscription { filter, func_key });
                    Ok(true)
                },
            )?,
        )?;

        // Inter-mod RPC: `host.export(name, fn)` & `host.call_export(plugin_id, name, ...)`
        let exports_ref = Arc::clone(&exports);
        host.set(
            "export",
            lua.create_function(move |lua, (name, func): (String, Function)| {
                if name.is_empty() || name.len() > 128 {
                    return Ok(false);
                }
                let mut guard = exports_ref
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("exports lock poisoned".into()))?;
                if !guard.contains_key(&name) && guard.len() >= MAX_EXPORTS_PER_PLUGIN {
                    return Err(mlua::Error::RuntimeError(
                        "maximum exports per plugin exceeded".into(),
                    ));
                }
                let key = lua.create_registry_value(func)?;
                guard.insert(name, key);
                Ok(true)
            })?,
        )?;

        let cq_rpc = Arc::clone(&cold_query);
        let self_name_rpc = plugin_name.clone();
        host.set(
            "call_export",
            lua.create_function(
                move |lua, (target_plugin, export_name, args): (String, String, MultiValue)| {
                    if target_plugin.is_empty() || export_name.is_empty() {
                        return Err(mlua::Error::RuntimeError(
                            "call_export requires plugin_id and export_name".into(),
                        ));
                    }
                    if target_plugin == self_name_rpc {
                        return Err(mlua::Error::RuntimeError(
                            "re-entrant self call_export is denied".into(),
                        ));
                    }
                    let mut arr = Vec::new();
                    for v in args.into_iter().take(16) {
                        arr.push(lua_value_to_json(&v, 0)?);
                    }
                    let args_json = serde_json::to_string(&serde_json::Value::Array(arr))
                        .map_err(|e| mlua::Error::RuntimeError(format!("args JSON error: {e}")))?;
                    let provider = {
                        let cq = cq_rpc.lock().map_err(|_| {
                            mlua::Error::RuntimeError("cold_query lock poisoned".into())
                        })?;
                        cq.clone()
                    };
                    let Some(provider) = provider else {
                        return Err(mlua::Error::RuntimeError(
                            "call_export unavailable without host provider".into(),
                        ));
                    };
                    match provider.call_export(&target_plugin, &export_name, &args_json) {
                        Ok(res_json) => {
                            let val: serde_json::Value = serde_json::from_str(&res_json)
                                .unwrap_or(serde_json::Value::Null);
                            json_to_lua_value(lua, &val, 0)
                        }
                        Err(status) => Err(mlua::Error::RuntimeError(format!(
                            "call_export `{target_plugin}.{export_name}` failed: {status:?}"
                        ))),
                    }
                },
            )?,
        )?;

        // Sandboxed per-mod file I/O, JSON presets, locale & structured logging
        let read_dir = mod_io_dir.clone();
        host.set(
            "read_mod_file",
            lua.create_function(move |_, rel_path: String| {
                let Some(ref root) = read_dir else {
                    return Ok(None);
                };
                let target = resolve_sandboxed_mod_path(root, "data", &rel_path, false)?;
                if !target.exists() {
                    return Ok(None);
                }
                let file = fs::File::open(&target).map_err(|e| {
                    mlua::Error::RuntimeError(format!("read_mod_file failed: {e}"))
                })?;
                let meta = file.metadata().map_err(|e| {
                    mlua::Error::RuntimeError(format!("read_mod_file stat failed: {e}"))
                })?;
                if meta.len() > MAX_MOD_FILE_BYTES as u64 {
                    return Err(mlua::Error::RuntimeError(
                        "mod file exceeds 256 KiB limit".into(),
                    ));
                }
                let mut buf = Vec::new();
                file.take((MAX_MOD_FILE_BYTES as u64) + 1)
                    .read_to_end(&mut buf)
                    .map_err(|e| mlua::Error::RuntimeError(format!("read_mod_file error: {e}")))?;
                if buf.len() > MAX_MOD_FILE_BYTES {
                    return Err(mlua::Error::RuntimeError(
                        "mod file exceeds 256 KiB limit".into(),
                    ));
                }
                let text = String::from_utf8(buf).map_err(|e| {
                    mlua::Error::RuntimeError(format!("mod file is not valid UTF-8: {e}"))
                })?;
                Ok(Some(text))
            })?,
        )?;

        let write_dir = mod_io_dir.clone();
        host.set(
            "write_mod_file",
            lua.create_function(move |_, (rel_path, content): (String, String)| {
                let Some(ref root) = write_dir else {
                    return Ok(false);
                };
                if content.len() > MAX_MOD_FILE_BYTES {
                    return Err(mlua::Error::RuntimeError(
                        "write_mod_file content exceeds 256 KiB limit".into(),
                    ));
                }
                let target = resolve_sandboxed_mod_path(root, "data", &rel_path, true)?;
                fs::write(&target, content.as_bytes()).map_err(|e| {
                    mlua::Error::RuntimeError(format!("write_mod_file failed: {e}"))
                })?;
                Ok(true)
            })?,
        )?;

        let preset_w_dir = mod_io_dir.clone();
        host.set(
            "export_preset",
            lua.create_function(move |_, (name, tbl): (String, Table)| {
                let Some(ref root) = preset_w_dir else {
                    return Ok(false);
                };
                if name.is_empty()
                    || name.len() > 64
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Ok(false);
                }
                let json_val = lua_value_to_json(&mlua::Value::Table(tbl), 0)?;
                let serialized = serde_json::to_string_pretty(&json_val)
                    .map_err(|e| mlua::Error::RuntimeError(format!("preset JSON error: {e}")))?;
                if serialized.len() > MAX_MOD_FILE_BYTES {
                    return Err(mlua::Error::RuntimeError(
                        "preset exceeds 256 KiB limit".into(),
                    ));
                }
                let target =
                    resolve_sandboxed_mod_path(root, "presets", &format!("{name}.json"), true)?;
                fs::write(&target, serialized.as_bytes()).map_err(|e| {
                    mlua::Error::RuntimeError(format!("export_preset failed: {e}"))
                })?;
                Ok(true)
            })?,
        )?;

        let preset_r_dir = mod_io_dir.clone();
        host.set(
            "import_preset",
            lua.create_function(move |lua, name: String| {
                let Some(ref root) = preset_r_dir else {
                    return Ok(mlua::Value::Nil);
                };
                if name.is_empty()
                    || name.len() > 64
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                {
                    return Ok(mlua::Value::Nil);
                }
                let target =
                    resolve_sandboxed_mod_path(root, "presets", &format!("{name}.json"), false)?;
                if !target.exists() {
                    return Ok(mlua::Value::Nil);
                }
                let text = fs::read_to_string(&target).map_err(|e| {
                    mlua::Error::RuntimeError(format!("import_preset failed: {e}"))
                })?;
                if text.len() > MAX_MOD_FILE_BYTES {
                    return Err(mlua::Error::RuntimeError(
                        "preset exceeds 256 KiB limit".into(),
                    ));
                }
                let json_val: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| mlua::Error::RuntimeError(format!("invalid preset JSON: {e}")))?;
                json_to_lua_value(lua, &json_val, 0)
            })?,
        )?;

        let cfg_locale = Arc::clone(&config);
        let qs_locale = Arc::clone(&query_state);
        host.set(
            "get_locale",
            lua.create_function(move |_, ()| {
                if let Some(loc) = cfg_locale.get("locale") {
                    return Ok(loc.clone());
                }
                let qs = qs_locale
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("query_state lock poisoned".into()))?;
                Ok(qs
                    .config
                    .get("locale")
                    .cloned()
                    .unwrap_or_else(|| "en-US".to_string()))
            })?,
        )?;

        let st_log = Arc::clone(&staged_triggers);
        let log_plugin = plugin_name.clone();
        host.set(
            "log",
            lua.create_function(move |_, (level_val, msg): (mlua::Value, String)| {
                let level: u8 = match level_val {
                    mlua::Value::Integer(i) if (0..=3).contains(&i) => i as u8,
                    mlua::Value::String(s) => match s.to_str()?.trim().to_ascii_lowercase().as_str() {
                        "debug" => 0,
                        "info" => 1,
                        "warn" | "warning" => 2,
                        "error" => 3,
                        _ => 1,
                    },
                    _ => 1,
                };
                let trimmed = if msg.len() > 2048 {
                    msg.chars().take(512).collect()
                } else {
                    msg
                };
                let mut guard = st_log.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError(
                        "staged action limit exceeded".into(),
                    ));
                }
                guard.push(DeferredPluginAction::LogMessage {
                    plugin_id: log_plugin.clone(),
                    level,
                    message: trimmed,
                });
                Ok(true)
            })?,
        )?;

        // --- Stage 10C Sprint B: Modern Scene Director, Multi-Slot Furniture, Wardrobe/Decals/Facial, Economy/Law & Controller UI ---
        let st_nav = Arc::clone(&staged_triggers);
        host.set(
            "navigate_to_node",
            lua.create_function(move |_, (scene_handle, target_node_id): (i64, String)| {
                if scene_handle == 0 || target_node_id.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_nav.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::NavigateToNode {
                    scene_id: scene_handle as u64,
                    target_node_id,
                });
                Ok(true)
            })?,
        )?;

        let st_stall = Arc::clone(&staged_triggers);
        host.set(
            "stall_scene_transition",
            lua.create_function(move |_, (scene_handle, stall_sec): (i64, f32)| {
                if scene_handle == 0 || !stall_sec.is_finite() || stall_sec < 0.0 {
                    return Ok(false);
                }
                let mut guard = st_stall.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::StallSceneTransition {
                    scene_id: scene_handle as u64,
                    stall_sec,
                });
                Ok(true)
            })?,
        )?;

        let st_replace = Arc::clone(&staged_triggers);
        host.set(
            "replace_scene_actor",
            lua.create_function(
                move |_, (scene_handle, role_slot, new_actor): (i64, String, i64)| {
                    if scene_handle == 0 || role_slot.is_empty() || new_actor == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_replace.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::ReplaceSceneActor {
                        scene_id: scene_handle as u64,
                        role_slot,
                        new_actor: new_actor as u64,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_trans = Arc::clone(&staged_triggers);
        host.set(
            "transition_to_scene",
            lua.create_function(move |_, (scene_handle, next_scene_id): (i64, String)| {
                if scene_handle == 0 || next_scene_id.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_trans.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::TransitionToScene {
                    scene_id: scene_handle as u64,
                    next_scene_hash: hash_canonical_str(&next_scene_id),
                });
                Ok(true)
            })?,
        )?;

        let st_reloc = Arc::clone(&staged_triggers);
        type RelocateSceneArgs = (
            i64,
            Option<String>,
            Option<f32>,
            Option<f32>,
            Option<f32>,
            Option<f32>,
        );
        host.set(
            "relocate_scene",
            lua.create_function(
                move |_,
                      (scene_handle, anchor_opt, x_opt, y_opt, z_opt, yaw_opt): RelocateSceneArgs| {
                    if scene_handle == 0 {
                        return Ok(false);
                    }
                    let anchor_hash = anchor_opt
                        .filter(|s| !s.is_empty())
                        .map(|s| hash_canonical_str(&s));
                    let pos_xyz = match (x_opt, y_opt, z_opt) {
                        (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => {
                            Some([x, y, z])
                        }
                        _ => None,
                    };
                    let yaw_rad = yaw_opt.unwrap_or(0.0);
                    if !yaw_rad.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_reloc.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::RelocateScene {
                        scene_id: scene_handle as u64,
                        anchor_hash,
                        pos_xyz,
                        yaw_rad,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_takeover = Arc::clone(&staged_triggers);
        host.set(
            "spectator_takeover",
            lua.create_function(
                move |_, (scene_handle, role_slot, actor_handle): (i64, String, i64)| {
                    if scene_handle == 0 || role_slot.is_empty() || actor_handle == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_takeover.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SpectatorTakeover {
                        scene_id: scene_handle as u64,
                        role_slot,
                        actor_handle: actor_handle as u64,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_seq = Arc::clone(&staged_triggers);
        host.set(
            "play_sequence",
            lua.create_function(move |_, (scene_handle, seq_id): (i64, String)| {
                if scene_handle == 0 || seq_id.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_seq.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::PlaySequence {
                    scene_id: scene_handle as u64,
                    sequence_hash: hash_canonical_str(&seq_id),
                });
                Ok(true)
            })?,
        )?;

        let cq_anchors = Arc::clone(&cold_query);
        host.set(
            "query_anchor_models",
            lua.create_function(move |lua, tag_prefix: Option<String>| {
                let out = lua.create_table()?;
                let cq = cq_anchors
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, m) in provider
                        .query_anchor_models(tag_prefix.as_deref())
                        .into_iter()
                        .enumerate()
                    {
                        let row = lua.create_table()?;
                        row.set("id", m.id)?;
                        let tags = lua.create_table()?;
                        for (ti, t) in m.tags.into_iter().enumerate() {
                            tags.set(ti + 1, t)?;
                        }
                        row.set("tags", tags)?;
                        let hashes = lua.create_table()?;
                        for (hi, h) in m.model_hashes.into_iter().enumerate() {
                            hashes.set(hi + 1, h as i64)?;
                        }
                        row.set("model_hashes", hashes)?;
                        let slots = lua.create_table()?;
                        for (si, sl) in m.slots.into_iter().enumerate() {
                            let srow = lua.create_table()?;
                            srow.set("slot_id", sl.slot_id)?;
                            srow.set("x", sl.offset_xyz[0])?;
                            srow.set("y", sl.offset_xyz[1])?;
                            srow.set("z", sl.offset_xyz[2])?;
                            srow.set("yaw_deg", sl.yaw_deg)?;
                            slots.set(si + 1, srow)?;
                        }
                        row.set("slots", slots)?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let cq_ginfo = Arc::clone(&cold_query);
        host.set(
            "get_garment_info",
            lua.create_function(move |lua, (actor_handle, slot_val): (i64, mlua::Value)| {
                if actor_handle == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let Some(slot) = parse_garment_slot(&slot_val)? else {
                    return Ok(mlua::Value::Nil);
                };
                let cq = cq_ginfo
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let Some(info) = cq
                    .as_ref()
                    .and_then(|p| p.get_garment_info(actor_handle as u64, slot))
                else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("slot", info.slot)?;
                tbl.set("state", garment_state_name(info.state).unwrap_or("worn"))?;
                tbl.set("drawable_id", info.drawable_id)?;
                tbl.set("thickness_mm", info.thickness_mm)?;
                tbl.set("always_remove", info.always_remove)?;
                tbl.set("never_remove", info.never_remove)?;
                tbl.set("strip_layer", info.strip_layer)?;
                tbl.set("has_open_variant", info.has_open_variant)?;
                tbl.set("has_displaced_variant", info.has_displaced_variant)?;
                tbl.set("has_removed_variant", info.has_removed_variant)?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let st_decal = Arc::clone(&staged_triggers);
        host.set(
            "apply_decal",
            lua.create_function(
                move |_,
                      (actor_handle, decal_id, zone_tag, opacity_opt, ttl_opt, wash_opt): (
                    i64,
                    String,
                    String,
                    Option<f32>,
                    Option<f32>,
                    Option<bool>,
                )| {
                    let opacity = opacity_opt.unwrap_or(1.0);
                    if actor_handle == 0
                        || decal_id.is_empty()
                        || zone_tag.is_empty()
                        || !opacity.is_finite()
                        || ttl_opt.is_some_and(|t| !t.is_finite() || t <= 0.0)
                    {
                        return Ok(false);
                    }
                    let mut guard = st_decal.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::ApplyDecal {
                        actor_handle: actor_handle as u64,
                        decal_id,
                        zone_tag,
                        opacity: opacity.clamp(0.0, 1.0),
                        ttl_sec: ttl_opt,
                        wash_in_water: wash_opt.unwrap_or(true),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_clear_decals = Arc::clone(&staged_triggers);
        host.set(
            "clear_decals",
            lua.create_function(move |_, (actor_handle, zone_opt): (i64, Option<String>)| {
                if actor_handle == 0 {
                    return Ok(false);
                }
                let mut guard = st_clear_decals.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::ClearDecals {
                    actor_handle: actor_handle as u64,
                    zone_tag: zone_opt.filter(|s| !s.is_empty()),
                });
                Ok(true)
            })?,
        )?;

        let cq_decals = Arc::clone(&cold_query);
        host.set(
            "get_decals",
            lua.create_function(move |lua, actor_handle: i64| {
                let out = lua.create_table()?;
                if actor_handle == 0 {
                    return Ok(out);
                }
                let cq = cq_decals
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, d) in provider.get_decals(actor_handle as u64).into_iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("decal_id", d.decal_id)?;
                        row.set("zone_tag", d.zone_tag)?;
                        row.set("opacity", d.opacity)?;
                        row.set("stacks", d.stacks)?;
                        row.set("wash_in_water", d.wash_in_water)?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let st_surf = Arc::clone(&staged_triggers);
        host.set(
            "set_surface_scalars",
            lua.create_function(move |_, (actor_handle, opts): (i64, Table)| {
                if actor_handle == 0 {
                    return Ok(false);
                }
                let wetness = opts.get::<Option<f32>>("wetness")?;
                let sweat = opts.get::<Option<f32>>("sweat")?;
                let dirt = opts.get::<Option<f32>>("dirt")?;
                if wetness.is_some_and(|v| !v.is_finite())
                    || sweat.is_some_and(|v| !v.is_finite())
                    || dirt.is_some_and(|v| !v.is_finite())
                {
                    return Ok(false);
                }
                let mut guard = st_surf.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SetSurfaceScalars {
                    actor_handle: actor_handle as u64,
                    wetness,
                    sweat,
                    dirt,
                });
                Ok(true)
            })?,
        )?;

        let cq_surf = Arc::clone(&cold_query);
        host.set(
            "get_surface_scalars",
            lua.create_function(move |lua, actor_handle: i64| {
                let cq = cq_surf
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let sc = cq
                    .as_ref()
                    .map(|p| p.get_surface_scalars(actor_handle as u64))
                    .unwrap_or_default();
                let tbl = lua.create_table()?;
                tbl.set("wetness", sc.wetness)?;
                tbl.set("sweat", sc.sweat)?;
                tbl.set("dirt", sc.dirt)?;
                Ok(tbl)
            })?,
        )?;

        let st_facial = Arc::clone(&staged_triggers);
        host.set(
            "set_facial_layer",
            lua.create_function(
                move |_,
                      (actor_handle, layer_val, expression, mask_opt, weight_opt, ttl_opt): (
                    i64,
                    mlua::Value,
                    String,
                    Option<u32>,
                    Option<f32>,
                    Option<f32>,
                )| {
                    let layer: u8 = match layer_val {
                        mlua::Value::Integer(n) if (0..=3).contains(&n) => n as u8,
                        mlua::Value::String(s) => match s.to_str()?.trim().to_ascii_lowercase().as_str() {
                            "base" | "base_expression" => 0,
                            "dialogue" | "speech" | "dialogue_speech" => 1,
                            "scene" | "scene_override" => 2,
                            "reactive" | "micro" | "reactive_micro" => 3,
                            _ => return Ok(false),
                        },
                        _ => return Ok(false),
                    };
                    let weight = weight_opt.unwrap_or(1.0);
                    let channel_mask = mask_opt.unwrap_or(0x1F);
                    if actor_handle == 0
                        || expression.is_empty()
                        || channel_mask == 0
                        || !weight.is_finite()
                        || ttl_opt.is_some_and(|t| !t.is_finite() || t <= 0.0)
                    {
                        return Ok(false);
                    }
                    let mut guard = st_facial.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::SetFacialLayer {
                        actor_handle: actor_handle as u64,
                        layer,
                        expression,
                        channel_mask,
                        weight: weight.clamp(0.0, 1.0),
                        ttl_sec: ttl_opt,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_clear_facial = Arc::clone(&staged_triggers);
        host.set(
            "clear_facial_layer",
            lua.create_function(move |_, (actor_handle, layer_val): (i64, mlua::Value)| {
                let layer: u8 = match layer_val {
                    mlua::Value::Integer(n) if (0..=3).contains(&n) => n as u8,
                    mlua::Value::String(s) => match s.to_str()?.trim().to_ascii_lowercase().as_str() {
                        "base" | "base_expression" => 0,
                        "dialogue" | "speech" | "dialogue_speech" => 1,
                        "scene" | "scene_override" => 2,
                        "reactive" | "micro" | "reactive_micro" => 3,
                        _ => return Ok(false),
                    },
                    _ => return Ok(false),
                };
                if actor_handle == 0 {
                    return Ok(false);
                }
                let mut guard = st_clear_facial.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::ClearFacialLayer {
                    actor_handle: actor_handle as u64,
                    layer,
                });
                Ok(true)
            })?,
        )?;

        let st_tcash = Arc::clone(&staged_triggers);
        host.set(
            "transfer_actor_cash",
            lua.create_function(move |_, (from_actor, to_actor, amount_cents): (i64, i64, i64)| {
                if from_actor == 0 || to_actor == 0 || amount_cents <= 0 {
                    return Ok(false);
                }
                let mut guard = st_tcash.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::TransferActorCash {
                    from_actor: from_actor as u64,
                    to_actor: to_actor as u64,
                    amount_cents,
                });
                Ok(true)
            })?,
        )?;

        let st_tweap = Arc::clone(&staged_triggers);
        host.set(
            "transfer_actor_weapon",
            lua.create_function(
                move |_, (from_actor, to_actor, weapon_val): (i64, i64, mlua::Value)| {
                    let weapon_hash = match weapon_val {
                        mlua::Value::Integer(n) => n as u64,
                        mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                        _ => 0,
                    };
                    if from_actor == 0 || to_actor == 0 || weapon_hash == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_tweap.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::TransferActorWeapon {
                        from_actor: from_actor as u64,
                        to_actor: to_actor as u64,
                        weapon_hash,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_sput = Arc::clone(&staged_triggers);
        host.set(
            "stash_put",
            lua.create_function(
                move |_,
                      (container_id, item_id, category, qty_opt, meta_opt): (
                    String,
                    String,
                    String,
                    Option<u32>,
                    Option<String>,
                )| {
                    let quantity = qty_opt.unwrap_or(1);
                    if container_id.is_empty() || item_id.is_empty() || category.is_empty() || quantity == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_sput.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::StashPut {
                        container_id,
                        item_id,
                        category,
                        quantity,
                        metadata: meta_opt.unwrap_or_default(),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_stake = Arc::clone(&staged_triggers);
        host.set(
            "stash_take",
            lua.create_function(
                move |_, (container_id, item_id, qty_opt): (String, String, Option<u32>)| {
                    let quantity = qty_opt.unwrap_or(1);
                    if container_id.is_empty() || item_id.is_empty() || quantity == 0 {
                        return Ok(false);
                    }
                    let mut guard = st_stake.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::StashTake {
                        container_id,
                        item_id,
                        quantity,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let cq_slist = Arc::clone(&cold_query);
        host.set(
            "stash_list",
            lua.create_function(move |lua, container_id: String| {
                let out = lua.create_table()?;
                if container_id.is_empty() {
                    return Ok(out);
                }
                let cq = cq_slist
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                if let Some(provider) = cq.as_ref() {
                    for (idx, item) in provider.stash_list(&container_id).into_iter().enumerate() {
                        let row = lua.create_table()?;
                        row.set("item_id", item.item_id)?;
                        row.set("category", item.category)?;
                        row.set("quantity", item.quantity)?;
                        row.set("metadata", item.metadata)?;
                        out.set(idx + 1, row)?;
                    }
                }
                Ok(out)
            })?,
        )?;

        let st_sound = Arc::clone(&staged_triggers);
        host.set(
            "emit_sound_stimulus",
            lua.create_function(
                move |_, (x, y, z, radius_m, tag, source_opt): (f32, f32, f32, f32, String, Option<i64>)| {
                    if !x.is_finite()
                        || !y.is_finite()
                        || !z.is_finite()
                        || !radius_m.is_finite()
                        || radius_m <= 0.0
                        || tag.is_empty()
                    {
                        return Ok(false);
                    }
                    let mut guard = st_sound.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::EmitSoundStimulus {
                        origin_xyz: [x, y, z],
                        radius_m,
                        tag,
                        source_actor: source_opt.filter(|&h| h != 0).map(|h| h as u64),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_crime = Arc::clone(&staged_triggers);
        host.set(
            "report_crime",
            lua.create_function(
                move |_, (suspect, crime_tag, sev_opt, witness_opt): (i64, String, Option<f32>, Option<i64>)| {
                    let severity = sev_opt.unwrap_or(0.5);
                    if suspect == 0 || crime_tag.is_empty() || !severity.is_finite() {
                        return Ok(false);
                    }
                    let mut guard = st_crime.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::ReportCrime {
                        suspect: suspect as u64,
                        crime_tag,
                        severity: severity.clamp(0.0, 1.0),
                        witness: witness_opt.filter(|&h| h != 0).map(|h| h as u64),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_arrest = Arc::clone(&staged_triggers);
        host.set(
            "trigger_arrest",
            lua.create_function(
                move |_, (suspect, officer_opt, reason_opt): (i64, Option<i64>, Option<String>)| {
                    let reason_tag = reason_opt.unwrap_or_else(|| "law.arrest".to_string());
                    if suspect == 0 || reason_tag.is_empty() {
                        return Ok(false);
                    }
                    let mut guard = st_arrest.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::TriggerArrest {
                        suspect: suspect as u64,
                        officer: officer_opt.filter(|&h| h != 0).map(|h| h as u64),
                        reason_tag,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_reg_zone = Arc::clone(&staged_triggers);
        host.set(
            "register_zone",
            lua.create_function(
                move |_, (zone_id, x, y, z, radius_m, tag_opt): (String, f32, f32, f32, f32, Option<String>)| {
                    if zone_id.is_empty()
                        || !x.is_finite()
                        || !y.is_finite()
                        || !z.is_finite()
                        || !radius_m.is_finite()
                        || radius_m <= 0.0
                    {
                        return Ok(false);
                    }
                    let mut guard = st_reg_zone.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::RegisterZone {
                        zone_id: zone_id.clone(),
                        owner_id: plugin_id_hash,
                        center_xyz: [x, y, z],
                        radius_m,
                        tag: tag_opt.unwrap_or(zone_id),
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_unreg_zone = Arc::clone(&staged_triggers);
        host.set(
            "unregister_zone",
            lua.create_function(move |_, zone_id: String| {
                if zone_id.is_empty() {
                    return Ok(false);
                }
                let mut guard = st_unreg_zone.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::UnregisterZone { zone_id });
                Ok(true)
            })?,
        )?;

        let st_modal = Arc::clone(&staged_triggers);
        host.set(
            "show_choice_modal",
            lua.create_function(
                move |_,
                      (req_id_val, title, prompt, options_tbl, opts_opt): (
                    mlua::Value,
                    String,
                    String,
                    Table,
                    Option<Table>,
                )| {
                    let request_id = match req_id_val {
                        mlua::Value::Integer(n) if n != 0 => n as u64,
                        mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                        _ => return Ok(false),
                    };
                    if title.is_empty() {
                        return Ok(false);
                    }
                    let mut options = Vec::new();
                    for item in options_tbl.sequence_values::<mlua::Value>() {
                        match item? {
                            mlua::Value::String(s) => {
                                let label = s.to_str()?.to_string();
                                options.push((label.clone(), label, None));
                            }
                            mlua::Value::Table(t) => {
                                let id: String = t.get("id")?;
                                let label: String = t.get::<Option<String>>("label")?.unwrap_or_else(|| id.clone());
                                let hint: Option<String> = t.get("hint")?;
                                options.push((id, label, hint));
                            }
                            _ => {}
                        }
                    }
                    if options.is_empty() {
                        return Ok(false);
                    }
                    let mut cancellable = true;
                    let mut timeout_sec = None;
                    if let Some(o) = opts_opt {
                        if let Ok(Some(c)) = o.get::<Option<bool>>("cancellable") {
                            cancellable = c;
                        }
                        if let Ok(Some(t)) = o.get::<Option<f32>>("timeout_sec") {
                            if !t.is_finite() || t <= 0.0 {
                                return Ok(false);
                            }
                            timeout_sec = Some(t);
                        }
                    }
                    let mut guard = st_modal.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::ShowChoiceModal {
                        request_id,
                        owner_id: plugin_id_hash,
                        title,
                        prompt,
                        options,
                        cancellable,
                        timeout_sec,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_cancel_modal = Arc::clone(&staged_triggers);
        host.set(
            "cancel_choice_modal",
            lua.create_function(move |_, ()| {
                let mut guard = st_cancel_modal.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::CancelChoiceModal);
                Ok(true)
            })?,
        )?;

        let st_qte = Arc::clone(&staged_triggers);
        host.set(
            "start_qte",
            lua.create_function(
                move |_, (qte_id_val, label, duration_sec, spec_tbl): (mlua::Value, String, f32, Table)| {
                    let qte_id = match qte_id_val {
                        mlua::Value::Integer(n) if n != 0 => n as u64,
                        mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                        _ => return Ok(false),
                    };
                    if label.is_empty() || !duration_sec.is_finite() || duration_sec <= 0.0 {
                        return Ok(false);
                    }
                    let kind_str = spec_tbl
                        .get::<Option<String>>("kind")?
                        .unwrap_or_else(|| "press".to_string());
                    let kind: u8 = match kind_str.trim().to_ascii_lowercase().as_str() {
                        "press" => 0,
                        "mash" => 1,
                        "timing_bar" | "timing" => 2,
                        _ => return Ok(false),
                    };
                    let target_vk = match spec_tbl.get::<Option<mlua::Value>>("key")? {
                        Some(mlua::Value::Integer(n)) if n > 0 => n as u32,
                        Some(mlua::Value::String(s)) => backlot_menu::KeyChord::parse(&s.to_str()?)
                            .map_or(0x5800, |c| c.vk_code),
                        _ => 0x5800,
                    };
                    let required_presses = spec_tbl.get::<Option<u32>>("presses")?.unwrap_or(5);
                    let sweet_min = spec_tbl.get::<Option<f32>>("sweet_min")?.unwrap_or(0.4);
                    let sweet_max = spec_tbl.get::<Option<f32>>("sweet_max")?.unwrap_or(0.6);
                    let cursor_speed = spec_tbl.get::<Option<f32>>("cursor_speed")?.unwrap_or(1.0);
                    let mut guard = st_qte.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::StartQte {
                        qte_id,
                        owner_id: plugin_id_hash,
                        label,
                        duration_sec,
                        kind,
                        target_vk,
                        required_presses,
                        sweet_min,
                        sweet_max,
                        cursor_speed,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_cancel_qte = Arc::clone(&staged_triggers);
        host.set(
            "cancel_qte",
            lua.create_function(move |_, ()| {
                let mut guard = st_cancel_qte.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::CancelQte);
                Ok(true)
            })?,
        )?;

        let st_upd_menu = Arc::clone(&staged_triggers);
        host.set(
            "update_menu_item",
            lua.create_function(move |_, (item_id, opts): (String, Table)| {
                if item_id.is_empty() {
                    return Ok(false);
                }
                let label = opts.get::<Option<String>>("label")?;
                let toggle = opts.get::<Option<bool>>("toggle")?;
                let slider = opts.get::<Option<f32>>("slider")?;
                let text = opts.get::<Option<String>>("text")?;
                let choice_selected = opts.get::<Option<usize>>("selected")?;
                let mut guard = st_upd_menu.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::UpdateMenuItem {
                    item_id_hash: hash_canonical_str(&item_id),
                    label,
                    toggle,
                    slider,
                    text,
                    choice_selected,
                });
                Ok(true)
            })?,
        )?;

        let st_ask_text = Arc::clone(&staged_triggers);
        host.set(
            "ask_text",
            lua.create_function(
                move |_, (req_id_val, title, default_opt): (mlua::Value, String, Option<String>)| {
                    let request_id = match req_id_val {
                        mlua::Value::Integer(n) if n != 0 => n as u64,
                        mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                        _ => return Ok(false),
                    };
                    if title.is_empty() {
                        return Ok(false);
                    }
                    let mut guard = st_ask_text.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::AskText {
                        request_id,
                        owner_id: plugin_id_hash,
                        title,
                        default_text: default_opt.unwrap_or_default(),
                    });
                    Ok(true)
                },
            )?,
        )?;

        // --- Stage 10C Sprint C: Corridor v2 Contacts, World Bone Reads, 3D Debug Draw & Prompt Visibility ---
        let cq_contacts = Arc::clone(&cold_query);
        let qs_contacts = Arc::clone(&query_state);
        host.set(
            "get_active_contacts",
            lua.create_function(move |lua, scene_handle: i64| {
                let out = lua.create_table()?;
                if scene_handle == 0 {
                    return Ok(out);
                }
                let sid = scene_handle as u64;
                let mut rows: Vec<(String, crate::hooks::CorridorTelemetrySnapshot)> = Vec::new();
                if let Ok(cq) = cq_contacts.lock() {
                    if let Some(provider) = cq.as_ref() {
                        rows = provider.get_active_contacts(sid);
                    }
                }
                if rows.is_empty() {
                    if let Ok(qs) = qs_contacts.lock() {
                        for ((s, sock), tel) in &qs.corridor_telemetry {
                            if *s == sid {
                                rows.push((sock.clone(), *tel));
                            }
                        }
                    }
                }
                for (idx, (sock, tel)) in rows.into_iter().enumerate() {
                    let row = lua.create_table()?;
                    row.set("socket_id", sock)?;
                    row.set("entry_contact", tel.entry_contact)?;
                    row.set("depth_m", tel.depth_m)?;
                    row.set("normalized_depth", tel.normalized_depth)?;
                    row.set("radial_offset_x", tel.radial_offset_m[0])?;
                    row.set("radial_offset_z", tel.radial_offset_m[1])?;
                    row.set("radial_strain", tel.radial_strain)?;
                    row.set("axial_velocity_mps", tel.axial_velocity_mps)?;
                    out.set(idx + 1, row)?;
                }
                Ok(out)
            })?,
        )?;

        let cq_bone = Arc::clone(&cold_query);
        host.set(
            "get_world_bone_transform",
            lua.create_function(move |lua, (actor_handle, bone_val): (i64, mlua::Value)| {
                if actor_handle == 0 {
                    return Ok(mlua::Value::Nil);
                }
                let bone_id: u16 = match bone_val {
                    mlua::Value::Integer(n) if (0..=u16::MAX as i64).contains(&n) => n as u16,
                    mlua::Value::String(s) => backlot_bridge::resolve_bone_id(&s.to_str()?),
                    _ => return Ok(mlua::Value::Nil),
                };
                let cq = cq_bone
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("cold_query lock poisoned".into()))?;
                let Some((pos, rot, scale)) = cq
                    .as_ref()
                    .and_then(|p| p.get_world_bone_transform(actor_handle as u64, bone_id))
                else {
                    return Ok(mlua::Value::Nil);
                };
                let tbl = lua.create_table()?;
                tbl.set("x", pos[0])?;
                tbl.set("y", pos[1])?;
                tbl.set("z", pos[2])?;
                tbl.set("qx", rot[0])?;
                tbl.set("qy", rot[1])?;
                tbl.set("qz", rot[2])?;
                tbl.set("qw", rot[3])?;
                tbl.set("sx", scale[0])?;
                tbl.set("sy", scale[1])?;
                tbl.set("sz", scale[2])?;
                Ok(mlua::Value::Table(tbl))
            })?,
        )?;

        let st_dline = Arc::clone(&staged_triggers);
        type DebugLineArgs = (f32, f32, f32, f32, f32, f32, Option<u32>, Option<f32>);
        host.set(
            "draw_debug_line",
            lua.create_function(
                move |_, (x1, y1, z1, x2, y2, z2, rgba_opt, ttl_opt): DebugLineArgs| {
                    let ttl_sec = ttl_opt.unwrap_or(0.0);
                    if ![x1, y1, z1, x2, y2, z2, ttl_sec].iter().all(|v| v.is_finite())
                        || ttl_sec < 0.0
                    {
                        return Ok(false);
                    }
                    let mut guard = st_dline.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::DrawDebugLine {
                        start_xyz: [x1, y1, z1],
                        end_xyz: [x2, y2, z2],
                        rgba: rgba_opt.unwrap_or(0xFF00_FF00),
                        ttl_sec,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_dsphere = Arc::clone(&staged_triggers);
        type DebugSphereArgs = (f32, f32, f32, f32, Option<u32>, Option<f32>);
        host.set(
            "draw_debug_sphere",
            lua.create_function(
                move |_, (x, y, z, radius_m, rgba_opt, ttl_opt): DebugSphereArgs| {
                    let ttl_sec = ttl_opt.unwrap_or(0.0);
                    if ![x, y, z, radius_m, ttl_sec].iter().all(|v| v.is_finite())
                        || radius_m <= 0.0
                        || ttl_sec < 0.0
                    {
                        return Ok(false);
                    }
                    let mut guard = st_dsphere.lock().map_err(|_| {
                        mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                    })?;
                    if guard.len() >= MAX_STAGED_ACTIONS {
                        return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                    }
                    guard.push(DeferredPluginAction::DrawDebugSphere {
                        center_xyz: [x, y, z],
                        radius_m,
                        rgba: rgba_opt.unwrap_or(0xFF00_FFFF),
                        ttl_sec,
                    });
                    Ok(true)
                },
            )?,
        )?;

        let st_pvis = Arc::clone(&staged_triggers);
        host.set(
            "set_prompt_visible",
            lua.create_function(move |_, (prompt_id, visible): (String, bool)| {
                if prompt_id.is_empty() {
                    return Ok(false);
                }
                validate_key_len(&prompt_id, "prompt_id")?;
                let mut guard = st_pvis.lock().map_err(|_| {
                    mlua::Error::RuntimeError("staged_triggers lock poisoned".into())
                })?;
                if guard.len() >= MAX_STAGED_ACTIONS {
                    return Err(mlua::Error::RuntimeError("staged action limit exceeded".into()));
                }
                guard.push(DeferredPluginAction::SetPromptVisible {
                    owner_id: plugin_id_hash,
                    prompt_id_hash: hash_canonical_str(&prompt_id),
                    visible,
                });
                Ok(true)
            })?,
        )?;

        globals.set("host", host)?;

        // Budget-enforced cooperative task helper: `backlot.spawn(function(ctx) ... end)`.
        // Raw `coroutine` remains stripped; every spawned thread gets the exact same `LUA_MASKCOUNT`
        // instruction-budget hook installed directly via `Thread::set_hook`.
        let backlot_tbl = lua.create_table()?;
        let tasks_spawn = Arc::clone(&tasks);
        let spawn_counter = Arc::clone(&hook_counter);
        let spawn_budget = Arc::clone(&hook_budget);
        let spawn_tripped = Arc::clone(&hook_tripped);
        backlot_tbl.set(
            "spawn",
            lua.create_function(move |lua, func: Function| {
                let mut guard = tasks_spawn
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("tasks lock poisoned".into()))?;
                if guard.len() >= MAX_SPAWNED_TASKS {
                    return Err(mlua::Error::RuntimeError(
                        "maximum concurrent spawned tasks (32) exceeded".into(),
                    ));
                }
                let thread = lua.create_thread(func)?;
                let counter = Arc::clone(&spawn_counter);
                let budget = Arc::clone(&spawn_budget);
                let tripped = Arc::clone(&spawn_tripped);
                thread.set_hook(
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
                let thread_key = lua.create_registry_value(thread)?;
                guard.push(SpawnedLuaTask {
                    thread_key,
                    wait: TaskWaitState::Ready,
                    started: false,
                });
                Ok(true)
            })?,
        )?;
        globals.set("backlot", backlot_tbl)?;

        // Install a persistent instruction-budget hook for the entire lifetime of `lua`
        // so that even code running during VM drop (`lua_close`) cannot hang the host.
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
            in_export,
            active_tick,
            empty_query_state,
            query_state,
            cold_query,
            staged_aborts,
            staged_triggers,
            staged_prompts,
            staged_radial,
            staged_meters,
            staged_menu_tabs,
            staged_menu_items,
            subscriptions,
            exports,
            tasks,
            raw_yield_key,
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
            HookKind::OnStateChanged => "on_state_changed",
            HookKind::OnRegionChanged => "on_region_changed",
            HookKind::OnTimeSkip => "on_time_skip",
            HookKind::OnConsoleCommand => "on_console_command",
            HookKind::OnScenePreparing => "on_scene_preparing",
            HookKind::OnSceneNodeEntering => "on_scene_node_entering",
            HookKind::OnOutfitChanged => "on_outfit_changed",
            HookKind::OnItemEquipped => "on_item_equipped",
            HookKind::OnEntityStreamedIn => "on_entity_streamed_in",
            HookKind::OnCombatStateChanged => "on_combat_state_changed",
            HookKind::OnActorWeaponChanged => "on_actor_weapon_changed",
            HookKind::OnFallLanded => "on_fall_landed",
            HookKind::OnRagdollChanged => "on_ragdoll_changed",
            HookKind::OnMenuOpen => "on_menu_open",
            HookKind::OnChoiceResolved => "on_choice_resolved",
            HookKind::OnQteFinished => "on_qte_finished",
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

    /// Returns `true` if the loaded Lua script defines the global function for `kind`,
    /// registered any `host.on(kind, ...)` subscription, or has spawned cooperative tasks
    /// (and, for `HookKind::OnFrame`, has the `on_frame` capability enabled).
    pub fn has_hook_callback(&self, kind: HookKind) -> bool {
        if kind == HookKind::OnFrame && !self.allow_on_frame {
            return false;
        }
        let fn_name = Self::lua_callback_name(kind);
        if self.lua.globals().get::<Function>(fn_name).is_ok() {
            return true;
        }
        if let Ok(subs) = self.subscriptions.lock() {
            if subs.get(&kind).is_some_and(|list| !list.is_empty()) {
                return true;
            }
        }
        if matches!(
            kind,
            HookKind::OnTick1Hz | HookKind::OnTickSim | HookKind::OnCustomEvent
        ) {
            if let Ok(tasks) = self.tasks.lock() {
                if !tasks.is_empty() {
                    return true;
                }
            }
        }
        false
    }

    pub fn has_active_tasks(&self) -> bool {
        self.tasks.lock().is_ok_and(|t| !t.is_empty())
    }

    pub fn export_names(&self) -> Vec<String> {
        self.exports
            .lock()
            .map(|g| g.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Invoke a Lua function previously registered via `host.export(name, fn)` under instruction budget
    /// and a re-entrancy guard.
    pub fn invoke_export(&self, name: &str, args_json: &str) -> Result<String, SdkStatus> {
        if self
            .in_export
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(SdkStatus::ReentrancyDenied);
        }
        struct ResetGuard<'a>(&'a AtomicBool);
        impl Drop for ResetGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reset = ResetGuard(&self.in_export);

        let res = self.with_instruction_budget(|| {
            let func: Function = {
                let guard = self
                    .exports
                    .lock()
                    .map_err(|_| mlua::Error::RuntimeError("exports lock poisoned".into()))?;
                let Some(key) = guard.get(name) else {
                    return Err(mlua::Error::RuntimeError("EXPORT_NOT_FOUND".into()));
                };
                self.lua.registry_value(key)?
            };
            let parsed_args: serde_json::Value =
                serde_json::from_str(args_json).unwrap_or(serde_json::Value::Array(Vec::new()));
            let mut mv = MultiValue::new();
            if let serde_json::Value::Array(arr) = parsed_args {
                for item in arr.into_iter().take(16) {
                    mv.push_back(json_to_lua_value(&self.lua, &item, 0)?);
                }
            }
            let ret: mlua::Value = func.call(mv)?;
            let ret_json = lua_value_to_json(&ret, 0)?;
            serde_json::to_string(&ret_json)
                .map_err(|e| mlua::Error::RuntimeError(format!("export return JSON error: {e}")))
        });

        match res {
            Ok(json) => Ok(json),
            Err(LuaSandboxError::BudgetExceeded { .. }) => Err(SdkStatus::BudgetExceeded),
            Err(LuaSandboxError::Lua(e)) => {
                if e.to_string().contains("EXPORT_NOT_FOUND") {
                    Err(SdkStatus::NotFound)
                } else {
                    Err(SdkStatus::InternalError)
                }
            }
        }
    }

    /// Invoke optional `on_reload_save()` before live hot-reload and return JSON-encoded state.
    pub fn capture_reload_state(&self) -> Option<String> {
        let Ok(func) = self.lua.globals().get::<Function>("on_reload_save") else {
            return None;
        };
        let res = self.with_instruction_budget(|| {
            let val: mlua::Value = func.call(())?;
            let json_val = lua_value_to_json(&val, 0)?;
            serde_json::to_string(&json_val)
                .map_err(|e| mlua::Error::RuntimeError(format!("reload state JSON error: {e}")))
        });
        res.ok()
    }

    /// Invoke optional `on_reload_restore(state)` after live hot-reload with previously captured JSON.
    pub fn restore_reload_state(&self, state_json: &str) -> Result<(), LuaSandboxError> {
        let Ok(func) = self.lua.globals().get::<Function>("on_reload_restore") else {
            return Ok(());
        };
        let parsed: serde_json::Value =
            serde_json::from_str(state_json).unwrap_or(serde_json::Value::Null);
        self.with_instruction_budget(|| {
            let val = json_to_lua_value(&self.lua, &parsed, 0)?;
            func.call::<()>(val)?;
            Ok(())
        })
    }

    /// Evaluate an interactive console Lua expression or statement under a tight instruction budget.
    pub fn eval_console_expr(
        &self,
        expr: &str,
        ctx: &mut HookDispatchContext,
    ) -> Result<String, String> {
        if expr.trim().is_empty() {
            return Ok(String::new());
        }
        self.active_tick.store(ctx.query.world_tick, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = Arc::clone(&ctx.query);
        }
        if let Ok(mut cq) = self.cold_query.lock() {
            *cq = ctx.cold_query().cloned();
        }
        if let Ok(mut g) = self.staged_aborts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_triggers.lock() {
            g.clear();
        }

        let trimmed = expr.trim();
        let res = self.with_instruction_budget_limit(10_000, || {
            let expr_chunk = format!("return ({trimmed})");
            let val: mlua::Value = match self
                .lua
                .load(&expr_chunk)
                .set_mode(ChunkMode::Text)
                .set_name("=console")
                .eval()
            {
                Ok(v) => v,
                Err(_) => self
                    .lua
                    .load(trimmed)
                    .set_mode(ChunkMode::Text)
                    .set_name("=console")
                    .eval()?,
            };
            match val {
                mlua::Value::Nil => Ok("nil".to_string()),
                mlua::Value::Boolean(b) => Ok(b.to_string()),
                mlua::Value::Integer(i) => Ok(i.to_string()),
                mlua::Value::Number(f) => Ok(format!("{f}")),
                mlua::Value::String(s) => Ok(s.to_str()?.to_string()),
                other => {
                    if let Ok(jv) = lua_value_to_json(&other, 0) {
                        Ok(serde_json::to_string(&jv).unwrap_or_else(|_| "<table?>".to_string()))
                    } else {
                        Ok(format!("{other:?}"))
                    }
                }
            }
        });

        self.active_tick.store(u64::MAX, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = Arc::clone(&self.empty_query_state);
        }
        if let Ok(mut cq) = self.cold_query.lock() {
            *cq = None;
        }

        match res {
            Ok(out) => {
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
                Ok(out)
            }
            Err(e) => {
                if let Ok(mut g) = self.staged_aborts.lock() {
                    g.clear();
                }
                if let Ok(mut g) = self.staged_triggers.lock() {
                    g.clear();
                }
                Err(e.to_string())
            }
        }
    }

    fn step_tasks(&self, kind: HookKind, delta_sec: f64, event_topic_hash: u64) -> mlua::Result<()> {
        let mut pending = {
            let Ok(mut guard) = self.tasks.lock() else {
                return Ok(());
            };
            if guard.is_empty() {
                return Ok(());
            }
            std::mem::take(&mut *guard)
        };

        let ctx_factory: Function = self.lua.registry_value(&self.raw_yield_key)?;
        let mut survivors = Vec::with_capacity(pending.len());

        for mut task in pending.drain(..) {
            let should_resume = match &mut task.wait {
                TaskWaitState::Ready => true,
                TaskWaitState::WaitSec(rem) => {
                    if matches!(kind, HookKind::OnTick1Hz | HookKind::OnTickSim) {
                        *rem -= delta_sec.max(0.0);
                        *rem <= 0.0
                    } else {
                        false
                    }
                }
                TaskWaitState::WaitEvent(topic) => {
                    kind == HookKind::OnCustomEvent && *topic == event_topic_hash
                }
            };

            if !should_resume {
                survivors.push(task);
                continue;
            }

            let thread: Thread = self.lua.registry_value(&task.thread_key)?;
            if thread.status() != ThreadStatus::Resumable {
                let _ = self.lua.remove_registry_value(task.thread_key);
                continue;
            }

            let resume_res: mlua::Result<(Option<String>, mlua::Value)> = if !task.started {
                task.started = true;
                let task_ctx: Table = ctx_factory.call(())?;
                thread.resume(task_ctx)
            } else {
                thread.resume(())
            };

            match resume_res {
                Ok((yield_kind, yield_arg)) => {
                    if thread.status() == ThreadStatus::Resumable {
                        task.wait = match yield_kind.as_deref() {
                            Some("wait_sec") => {
                                let sec = match yield_arg {
                                    mlua::Value::Number(f) if f.is_finite() => f.max(0.0),
                                    mlua::Value::Integer(i) => (i as f64).max(0.0),
                                    _ => 0.0,
                                };
                                TaskWaitState::WaitSec(sec)
                            }
                            Some("wait_event") => {
                                let topic_hash = match yield_arg {
                                    mlua::Value::String(s) => hash_canonical_str(&s.to_str()?),
                                    mlua::Value::Integer(i) => i as u64,
                                    _ => 0,
                                };
                                TaskWaitState::WaitEvent(topic_hash)
                            }
                            _ => TaskWaitState::Ready,
                        };
                        survivors.push(task);
                    } else {
                        let _ = self.lua.remove_registry_value(task.thread_key);
                    }
                }
                Err(err) => {
                    let _ = self.lua.remove_registry_value(task.thread_key);
                    // Put remaining survivors back before propagating error.
                    if let Ok(mut guard) = self.tasks.lock() {
                        guard.extend(survivors);
                    }
                    return Err(err);
                }
            }
        }

        if let Ok(mut guard) = self.tasks.lock() {
            // Preserve any newly spawned tasks added while stepping.
            survivors.append(&mut *guard);
            *guard = survivors;
        }
        Ok(())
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
        if let Ok(mut cq) = self.cold_query.lock() {
            *cq = ctx.cold_query().cloned();
        }
        if let Ok(mut g) = self.staged_aborts.lock() {
            g.clear();
        }
        if let Ok(mut g) = self.staged_triggers.lock() {
            g.clear();
        }
        self.clear_staged_ui_and_menu();

        let payload_clone = ctx.active_payload().cloned();

        let res = self.with_instruction_budget_limit(budget, || {
            let globals = self.lua.globals();
            let mut hook_res = HookResult::PassThrough;

            if let Ok(func) = globals.get::<Function>(fn_name) {
                let ev_view = HookEventView {
                    tick: event.tick,
                    scene_handle: event.scene_handle,
                    actor_handle: event.actor_handle,
                    param_hash: event.param_hash,
                    delta_sec,
                    delta_ms,
                    payload: payload_clone.clone(),
                    active_tick: Arc::clone(&self.active_tick),
                };
                let ret: Option<String> = func.call(ev_view)?;
                if ret.as_deref() == Some("handled") {
                    hook_res = HookResult::Handled;
                }
            }

            if hook_res != HookResult::Handled {
                let matching_funcs: Vec<Function> = {
                    let guard = self.subscriptions.lock().map_err(|_| {
                        mlua::Error::RuntimeError("subscriptions lock poisoned".into())
                    })?;
                    let mut list = Vec::new();
                    if let Some(subs) = guard.get(&kind) {
                        for sub in subs {
                            if sub.filter.matches(event) {
                                list.push(self.lua.registry_value(&sub.func_key)?);
                            }
                        }
                    }
                    list
                };
                for sub_fn in matching_funcs {
                    let ev_view = HookEventView {
                        tick: event.tick,
                        scene_handle: event.scene_handle,
                        actor_handle: event.actor_handle,
                        param_hash: event.param_hash,
                        delta_sec,
                        delta_ms,
                        payload: payload_clone.clone(),
                        active_tick: Arc::clone(&self.active_tick),
                    };
                    let ret: Option<String> = sub_fn.call(ev_view)?;
                    if ret.as_deref() == Some("handled") {
                        hook_res = HookResult::Handled;
                        break;
                    }
                }
            }

            if matches!(
                kind,
                HookKind::OnTick1Hz | HookKind::OnTickSim | HookKind::OnCustomEvent
            ) {
                let dt = if delta_sec > 0.0 {
                    delta_sec as f64
                } else if kind == HookKind::OnTick1Hz {
                    1.0
                } else {
                    0.05
                };
                self.step_tasks(kind, dt, event.param_hash)?;
            }

            Ok(hook_res)
        });

        // Invalidate epoch and release the shared query snapshot so host Arc refcount returns to 1.
        self.active_tick.store(u64::MAX, Ordering::Release);
        if let Ok(mut qs) = self.query_state.lock() {
            *qs = Arc::clone(&self.empty_query_state);
        }
        if let Ok(mut cq) = self.cold_query.lock() {
            *cq = None;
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
                    emergency_mask: 0b111,
                },
                DeferredPluginAction::AcquireLease {
                    actor_handle,
                    owner_hash: sb.plugin_id_hash(),
                    scope: 5,
                    priority: 1,
                    ttl_sec: None,
                    emergency_mask: 0b111,
                },
            ]
        );
    }

    #[test]
    fn sprint_a_string_helpers_try_call_and_budgeted_spawn_tasks() {
        let sb = LuaPluginSandbox::new("sprint_a_tasks", 2 * 1024 * 1024, 15_000).unwrap();
        sb.load_script(
            r#"
            assert(coroutine == nil, "raw coroutine must remain stripped")
            assert(string.find == nil, "regex string.find must remain stripped")

            -- O(N) string helpers
            local parts = string.split("a,b,c", ",")
            assert(#parts == 3 and parts[1] == "a" and parts[3] == "c")
            assert(string.trim("  hello \t\n ") == "hello")
            assert(string.replace("foo bar foo", "foo", "baz") == "baz bar baz")
            assert(string.starts_with("Status.Defeated.Cuffed", "Status.Defeated") == true)
            assert(string.ends_with("plugin.lua", ".lua") == true)

            -- Safe host.try_call catches ordinary errors
            local ok1, val1 = host.try_call(function(x) return x * 2 end, 21)
            assert(ok1 == true and val1 == 42)
            local ok2, err2 = host.try_call(function() error("boom") end)
            assert(ok2 == false and string.starts_with(err2, "runtime error") or err2 ~= nil)

            -- Cooperative budgeted task
            backlot.spawn(function(ctx)
                host.log("info", "step1")
                ctx:wait_sec(2.0)
                host.log("info", "step2")
                ctx:wait_event("wake_up")
                host.log("info", "step3")
            end)

            function on_tick_1hz(ev)
                return "pass"
            end
            "#,
        )
        .expect("load script");

        let mut ctx = HookDispatchContext::new(vec![]);
        // Tick 1: starts task -> logs step1, yields wait_sec(2.0)
        let ev1 = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, crate::abi::pack_delta_us(1.0));
        sb.invoke_hook(&ev1, &mut ctx).unwrap();
        let a1 = ctx.drain_actions();
        assert_eq!(a1.len(), 1);

        // Tick 2 (1.0s elapsed): remaining 1.0s -> does not resume yet
        let ev2 = HookEvent::new(HookKind::OnTick1Hz, 2, 0, 0, crate::abi::pack_delta_us(1.0));
        sb.invoke_hook(&ev2, &mut ctx).unwrap();
        assert!(ctx.drain_actions().is_empty());

        // Tick 3 (2.0s elapsed): resumes -> logs step2, yields wait_event("wake_up")
        let ev3 = HookEvent::new(HookKind::OnTick1Hz, 3, 0, 0, crate::abi::pack_delta_us(1.0));
        sb.invoke_hook(&ev3, &mut ctx).unwrap();
        assert_eq!(ctx.drain_actions().len(), 1);

        // Custom event wake_up: resumes -> logs step3 and finishes
        let ev_wake = HookEvent::new(
            HookKind::OnCustomEvent,
            4,
            0,
            0,
            hash_canonical_str("wake_up"),
        );
        sb.invoke_hook(&ev_wake, &mut ctx).unwrap();
        assert_eq!(ctx.drain_actions().len(), 1);
        assert!(!sb.has_active_tasks());

        // Verify infinite loop inside `backlot.spawn` STILL trips `BudgetExceeded`,
        // and `host.try_call` cannot swallow `BudgetExceeded`.
        let sb_dos = LuaPluginSandbox::new("dos_task", 2 * 1024 * 1024, 5_000).unwrap();
        sb_dos
            .load_script(
                r#"
                backlot.spawn(function(ctx)
                    host.try_call(function()
                        while true do end
                    end)
                end)
                "#,
            )
            .unwrap();
        let mut ctx2 = HookDispatchContext::new(vec![]);
        let ev_dos = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, crate::abi::pack_delta_us(1.0));
        assert_eq!(sb_dos.invoke_hook(&ev_dos, &mut ctx2), Err(SdkStatus::BudgetExceeded));
    }

    #[test]
    fn sprint_a_cold_queries_filtered_hooks_exports_mod_io_and_hot_reload() {
        use crate::hooks::{
            ChannelQuerySnapshot, RelationshipSnapshot, RumorSnapshot,
        };
        use crate::plugin_dir::load_plugins_from_dir;

        #[derive(Debug)]
        struct FakeCold;
        impl ColdQueryProvider for FakeCold {
            fn state_get(
                &self,
                target: StateTarget,
                key: &str,
                _owner: &str,
            ) -> Option<StateValue> {
                if target == StateTarget::World && key == "heat" {
                    Some(StateValue::Int(7))
                } else {
                    None
                }
            }
            fn query_channel(&self, _actor: u64, channel_id: u8) -> ChannelQuerySnapshot {
                if channel_id == 0 {
                    ChannelQuerySnapshot {
                        mask: 0b101,
                        scalar: 1.0,
                        flag: true,
                        owner_count: 1,
                    }
                } else {
                    ChannelQuerySnapshot::default()
                }
            }
            fn has_tag_prefix(&self, _actor: u64, prefix: &str) -> bool {
                prefix == "Status.Defeated"
            }
            fn is_body_zone_exposed(&self, _actor: u64, zone_tag: &str) -> bool {
                zone_tag == "BodyZone.Torso"
            }
            fn get_actor_identity(
                &self,
                actor: u64,
            ) -> Option<backlot_bridge::ActorIdentitySnapshot> {
                let (raw, gen) = unpack_opaque_handle(actor);
                Some(backlot_bridge::ActorIdentitySnapshot {
                    actor_handle: EntityHandle::new(raw, gen),
                    display_name: "Sheriff".to_string(),
                    model_hash: 0xAA55,
                    body_type: "masculine",
                    species: "human",
                    rig_profile: "human_biped",
                    posture: "standing",
                    is_law_enforcement: true,
                    is_companion: false,
                    heading_yaw_rad: 0.5,
                })
            }
            fn get_player_companions(&self) -> Vec<u64> {
                vec![99]
            }
            fn list_tracked_actors(&self) -> Vec<u64> {
                vec![10, 99]
            }
            fn get_relationship(&self, _a: u64, _b: u64) -> Option<RelationshipSnapshot> {
                Some(RelationshipSnapshot {
                    affinity: 0.6,
                    trust: 0.4,
                    tension: 0.1,
                    interaction_count: 3,
                    last_interaction_tick: 50,
                })
            }
            fn get_district_rumors(&self, _d: u64) -> Vec<RumorSnapshot> {
                vec![RumorSnapshot {
                    kind: "brawl".to_string(),
                    actor_handle: 10,
                    intensity: 0.8,
                    tick: 12,
                }]
            }
            fn get_effective_stat(&self, _actor: u64, _stat: &str, base: f32) -> f32 {
                base * 1.5
            }
            fn is_plugin_loaded(&self, id: &str) -> bool {
                id == "partner_mod"
            }
            fn is_pack_loaded(&self, id: &str) -> bool {
                id == "core_pack"
            }
            fn call_export(
                &self,
                plugin_id: &str,
                export_name: &str,
                args_json: &str,
            ) -> Result<String, SdkStatus> {
                if plugin_id == "partner_mod" && export_name == "double" {
                    let arr: Vec<i64> = serde_json::from_str(args_json).unwrap_or_default();
                    return Ok(format!("{}", arr.first().copied().unwrap_or(0) * 2));
                }
                Err(SdkStatus::NotFound)
            }
        }

        let tmp = std::env::temp_dir().join(format!(
            "backlot_sprint_a_lua_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let sb = LuaPluginSandbox::with_plugin_dir_and_config(
            "tester_mod",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
            Some(tmp.clone()),
            BTreeMap::from([("locale".to_string(), "fr-FR".to_string())]),
        )
        .unwrap();

        sb.load_script(
            r#"
            host.export("greet", function(name) return "hi " .. name end)

            host.on("custom_event", { topic = "quest.update" }, function(ev)
                assert(ev.payload.stage == 2)
                assert(host.state_get("world", 0, "heat") == 7)
                assert(host.query_channel(ev.actor_handle, "control_lock").mask == 5)
                assert(host.has_tag(ev.actor_handle, "Status.Defeated") == true)
                assert(host.is_body_zone_exposed(ev.actor_handle, "BodyZone.Torso") == true)
                local id = host.get_actor_identity(ev.actor_handle)
                assert(id.display_name == "Sheriff" and id.is_law_enforcement == true)
                assert(#host.get_player_companions() == 1)
                assert(#host.list_tracked_actors() == 2)
                assert(math.abs(host.get_relationship(10, 99).affinity - 0.6) < 1e-4)
                assert(#host.get_district_rumors("valentine") == 1)
                assert(math.abs(host.get_effective_stat(10, "speed", 2.0) - 3.0) < 1e-4)
                assert(host.is_plugin_loaded("partner_mod") == true)
                assert(host.is_pack_loaded("core_pack") == true)
                assert(host.call_export("partner_mod", "double", 21) == 42)
                assert(host.get_locale() == "fr-FR")

                assert(host.write_mod_file("notes.txt", "hello world") == true)
                assert(host.read_mod_file("notes.txt") == "hello world")
                assert(host.export_preset("default", { intensity = 0.75 }) == true)
                local p = host.import_preset("default")
                assert(math.abs(p.intensity - 0.75) < 1e-5)

                assert(host.state_set("world", 0, "heat", 9, { persist = true }) == true)
                assert(host.acquire_channel(ev.actor_handle, "control_lock", "cuffs", 3, 5.0) == true)
                assert(host.release_channel(ev.actor_handle, "control_lock", "cuffs") == true)
                assert(host.add_tag(ev.actor_handle, "Status.Defeated.Bound", 30.0) == true)
                assert(host.remove_tag(ev.actor_handle, "Status.Defeated.Bound") == true)
                assert(host.adjust_relationship(10, 99, 0.2, 0.1, -0.05) == true)
                assert(host.record_rumor("valentine", 10, "brawl", 0.9) == true)
                assert(host.set_stat_modifier(10, "speed", "debuff", "mul", 0.8, 10.0) == true)
                assert(host.clear_stat_modifier(10, "speed", "debuff") == true)
                assert(host.advance_game_clock(120.0) == true)
                assert(host.resolve_consequences(10, "defeat") == true)
                assert(host.emit_event("custom.struct", 10, { ok = true, n = 3 }) == true)
                return "handled"
            end)
            "#,
        )
        .expect("load script");

        assert_eq!(sb.export_names(), vec!["greet".to_string()]);
        assert_eq!(
            sb.invoke_export("greet", r#"["Arthur"]"#).unwrap(),
            r#""hi Arthur""#
        );

        let actor = crate::abi::pack_opaque_handle(10, 1);
        let mut ctx = HookDispatchContext::new(vec![])
            .with_cold_query(Arc::new(FakeCold))
            .with_payload(HookPayloadData {
                kind: HookKind::OnCustomEvent as u32,
                topic_hash: hash_canonical_str("quest.update"),
                payload_utf8: r#"{"stage":2}"#.to_string(),
                extra_u64: 0,
                extra_f32: 0.0,
            });
        let ev = HookEvent::new(
            HookKind::OnCustomEvent,
            5,
            0,
            actor,
            hash_canonical_str("quest.update"),
        );
        assert_eq!(sb.invoke_hook(&ev, &mut ctx), Ok(HookResult::Handled));
        assert_eq!(ctx.drain_actions().len(), 12);

        // REPL evaluation
        let repl_out = sb.eval_console_expr("2 + 2", &mut ctx).unwrap();
        assert_eq!(repl_out, "4");

        // Live hot-reload with state preservation & rollback on syntax error
        let reload_dir = tmp.join("plugins_reload");
        fs::create_dir_all(&reload_dir).unwrap();
        let mod_path = reload_dir.join("counter.lua");
        fs::write(
            &mod_path,
            r#"
            count = 1
            function on_reload_save() return { count = count } end
            function on_reload_restore(st) count = st.count end
            function on_tick_1hz(ev) count = count + 1 end
            host.export("get_count", function() return count end)
            "#,
        )
        .unwrap();

        let mut dispatcher = crate::hooks::HookDispatcher::default();
        let mut set = load_plugins_from_dir(&reload_dir, &mut dispatcher).unwrap();
        let mut ui = UiRegistry::default();
        let mut menu = MenuHost::new();
        let tick_ev = HookEvent::new(HookKind::OnTick1Hz, 1, 0, 0, 0);
        dispatcher.dispatch(&tick_ev, &mut ctx).unwrap();
        assert_eq!(set.call_lua_export("counter", "get_count", "[]").unwrap(), "2");

        // Edit script to add +10 per tick, reload -> count preserved at 2!
        fs::write(
            &mod_path,
            r#"
            count = 0
            function on_reload_save() return { count = count } end
            function on_reload_restore(st) count = st.count end
            function on_tick_1hz(ev) count = count + 10 end
            host.export("get_count", function() return count end)
            "#,
        )
        .unwrap();
        let outcome = set.reload_lua_plugin("counter", &mut dispatcher, &mut ui, &mut menu);
        assert!(outcome.succeeded && outcome.state_preserved);
        assert_eq!(set.call_lua_export("counter", "get_count", "[]").unwrap(), "2");
        dispatcher.dispatch(&tick_ev, &mut ctx).unwrap();
        assert_eq!(set.call_lua_export("counter", "get_count", "[]").unwrap(), "12");

        // Write broken syntax -> reload fails cleanly and previous sandbox keeps working!
        fs::write(&mod_path, "function broken( end").unwrap();
        let bad_outcome = set.reload_lua_plugin("counter", &mut dispatcher, &mut ui, &mut menu);
        assert!(!bad_outcome.succeeded);
        assert_eq!(set.call_lua_export("counter", "get_count", "[]").unwrap(), "12");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn sprint_b_lua_host_bindings_and_hooks_work() {
        use crate::hooks::{
            AnchorModelSnapshot, AnchorSlotSnapshot, ColdQueryProvider, DecalSnapshot,
            GarmentInfoSnapshot, StashItemSnapshot, SurfaceScalarsSnapshot,
        };

        #[derive(Debug)]
        struct FakeSprintBCold;
        impl ColdQueryProvider for FakeSprintBCold {
            fn query_anchor_models(&self, _tag: Option<&str>) -> Vec<AnchorModelSnapshot> {
                vec![AnchorModelSnapshot {
                    id: "bench_wood".to_string(),
                    model_hashes: vec![111, 222],
                    tags: vec!["Furniture.Bench".to_string()],
                    slots: vec![AnchorSlotSnapshot {
                        slot_id: "left".to_string(),
                        offset_xyz: [-0.4, 0.0, 0.45],
                        yaw_deg: 0.0,
                    }],
                }]
            }
            fn get_garment_info(&self, _actor: u64, slot: u8) -> Option<GarmentInfoSnapshot> {
                Some(GarmentInfoSnapshot {
                    slot,
                    state: 0,
                    drawable_id: 4,
                    thickness_mm: 5.0,
                    always_remove: false,
                    never_remove: true,
                    strip_layer: 2,
                    has_open_variant: true,
                    has_displaced_variant: false,
                    has_removed_variant: true,
                })
            }
            fn get_decals(&self, _actor: u64) -> Vec<DecalSnapshot> {
                vec![DecalSnapshot {
                    decal_id: "mud".to_string(),
                    zone_tag: "BodyZone.Torso".to_string(),
                    opacity: 0.75,
                    stacks: 2,
                    wash_in_water: true,
                }]
            }
            fn get_surface_scalars(&self, _actor: u64) -> SurfaceScalarsSnapshot {
                SurfaceScalarsSnapshot {
                    wetness: 0.4,
                    sweat: 0.2,
                    dirt: 0.6,
                }
            }
            fn stash_list(&self, _container_id: &str) -> Vec<StashItemSnapshot> {
                vec![StashItemSnapshot {
                    item_id: "hat".to_string(),
                    category: "wardrobe".to_string(),
                    quantity: 1,
                    metadata: r#"{"color":"black"}"#.to_string(),
                }]
            }
        }

        let sb = LuaPluginSandbox::new(
            "sprint_b_mod",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .unwrap();

        sb.load_script(
            r#"
            host.on("scene_preparing", function(ev)
                local anchors = host.query_anchor_models("Furniture.Bench")
                assert(#anchors == 1 and anchors[1].id == "bench_wood" and #anchors[1].slots == 1)

                local g = host.get_garment_info(ev.actor_handle, "outerwear")
                assert(g ~= nil and g.never_remove == true and g.strip_layer == 2)

                local decals = host.get_decals(ev.actor_handle)
                assert(#decals == 1 and decals[1].decal_id == "mud" and decals[1].stacks == 2)

                local surf = host.get_surface_scalars(ev.actor_handle)
                assert(math.abs(surf.dirt - 0.6) < 1e-4)

                local items = host.stash_list("locker_1")
                assert(#items == 1 and items[1].item_id == "hat" and items[1].quantity == 1)

                assert(host.register_hotkey("open_radial", "Open Radial", "LB+DPadDown") == true)
                assert(host.queue_trigger_scene("scene_a", { ev.actor_handle }, { anchor = "bench_wood", auto_sort_roles = true, start_node = "sit" }) == true)
                assert(host.navigate_to_node(1, "climax") == true)
                assert(host.stall_scene_transition(1, 3.5) == true)
                assert(host.replace_scene_actor(1, "role_a", ev.actor_handle) == true)
                assert(host.transition_to_scene(1, "scene_b") == true)
                assert(host.relocate_scene(1, "bench_wood", 10.0, 20.0, 30.0, 1.5) == true)
                assert(host.spectator_takeover(1, "role_a", ev.actor_handle) == true)
                assert(host.play_sequence(1, "evening_arc") == true)

                assert(host.apply_decal(ev.actor_handle, "mud", "BodyZone.Torso", 0.5, 60.0, true) == true)
                assert(host.clear_decals(ev.actor_handle, "BodyZone.Torso") == true)
                assert(host.set_surface_scalars(ev.actor_handle, { wetness = 0.8, sweat = 0.3, dirt = 0.1 }) == true)

                assert(host.set_facial_layer(ev.actor_handle, "scene_override", "smile", 0x1F, 0.9, 10.0) == true)
                assert(host.clear_facial_layer(ev.actor_handle, "scene_override") == true)

                assert(host.transfer_actor_cash(ev.actor_handle, ev.actor_handle, 50) == true)
                assert(host.transfer_actor_weapon(ev.actor_handle, ev.actor_handle, "WEAPON_REVOLVER") == true)
                assert(host.stash_put("locker_1", "hat", "wardrobe", 1, "{}") == true)
                assert(host.stash_take("locker_1", "hat", 1) == true)

                assert(host.emit_sound_stimulus(1.0, 2.0, 3.0, 15.0, "shouting", ev.actor_handle) == true)
                assert(host.report_crime(ev.actor_handle, "disturbance", 0.7, ev.actor_handle) == true)
                assert(host.trigger_arrest(ev.actor_handle, ev.actor_handle, "brawl") == true)
                assert(host.register_zone("saloon", 10.0, 20.0, 30.0, 8.0, "Zone.Saloon") == true)
                assert(host.unregister_zone("saloon") == true)

                assert(host.show_choice_modal(42, "Pick one", "Choose wisely", {
                    { id = "yes", label = "Yes", hint = "Accept" },
                    { id = "no", label = "No" },
                }, { cancellable = true, timeout_sec = 10.0 }) == true)
                assert(host.cancel_choice_modal() == true)
                assert(host.start_qte(77, "Struggle", 5.0, { kind = "mash", key = "A", presses = 8 }) == true)
                assert(host.cancel_qte() == true)
                assert(host.update_menu_item("status_row", { label = "Updated", text = "Ready" }) == true)
                assert(host.ask_text(99, "Enter name", "Arthur") == true)

                return "handled"
            end)
            "#,
        )
        .expect("load sprint b script");

        let actor = crate::abi::pack_opaque_handle(10, 1);
        let mut ctx = HookDispatchContext::new(vec![1])
            .with_cold_query(Arc::new(FakeSprintBCold));
        let ev = HookEvent::new(HookKind::OnScenePreparing, 1, 0, actor, 0);
        assert_eq!(sb.invoke_hook(&ev, &mut ctx), Ok(HookResult::Handled));
        let actions = ctx.drain_actions();
        assert_eq!(actions.len(), 29);
    }
}
