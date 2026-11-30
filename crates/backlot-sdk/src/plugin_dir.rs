use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use backlot_menu::{HotkeyConflict, HotkeyRegistry, MenuHost};

use crate::{
    abi::{HookKind, SdkStatus},
    hooks::{AddressLookupTable, HookDispatchContext, HookDispatcher},
    loader::{load_native_plugin_full, LoadedNativePlugin},
    lua_sandbox::{
        LuaPluginSandbox, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
    },
    menu_manifest::{apply_menu_manifest, load_menu_manifest_bounded},
    plugin_manifest::{
        load_plugin_manifest_bounded, sort_manifested_plugins, PluginManifest, CAPABILITY_ON_FRAME,
    },
    ui::UiRegistry,
};

/// Maximum permitted `.lua` script file size loaded from disk (2 MiB).
pub const MAX_LUA_SCRIPT_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginKind {
    NativeCAbi,
    Lua54,
}

#[derive(Debug, Clone)]
pub struct LoadedPluginRecord {
    pub name: String,
    pub path: PathBuf,
    pub kind: PluginKind,
    pub plugin_id_hash: u64,
    pub display_name: Option<String>,
    pub version: Option<String>,
    pub author: Option<String>,
    pub description: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PluginLoadFailure {
    pub path: PathBuf,
    pub kind: PluginKind,
    pub error: String,
}

/// Lightweight thread-safe router for synchronous inter-mod Lua RPC (`host.call_export`).
#[derive(Debug, Clone, Default)]
pub struct PluginExportRouter {
    slots: Vec<(String, Arc<Mutex<LuaPluginSandbox>>)>,
}

impl PluginExportRouter {
    pub fn call_export(
        &self,
        plugin_id: &str,
        export_name: &str,
        args_json: &str,
    ) -> Result<String, SdkStatus> {
        let Some((_, sb)) = self.slots.iter().find(|(name, _)| name == plugin_id) else {
            return Err(SdkStatus::NotFound);
        };
        let Ok(guard) = sb.try_lock() else {
            return Err(SdkStatus::ReentrancyDenied);
        };
        guard.invoke_export(export_name, args_json)
    }

    pub fn extend_from(&mut self, other: &PluginExportRouter) {
        self.slots.extend(other.slots.iter().cloned());
    }
}

/// Result of a live Lua plugin hot-reload attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginReloadOutcome {
    pub plugin_name: String,
    pub path: PathBuf,
    pub succeeded: bool,
    pub state_preserved: bool,
    pub error: Option<String>,
}

#[derive(Debug)]
struct LuaPluginSlot {
    name: String,
    plugin_id_hash: u64,
    path: PathBuf,
    config: BTreeMap<String, String>,
    allow_on_frame: bool,
    last_modified: Option<SystemTime>,
    sandbox: Arc<Mutex<LuaPluginSandbox>>,
}

const ALL_LUA_HOOK_KINDS: [HookKind; 35] = [
    HookKind::OnSceneStart,
    HookKind::OnSceneEnd,
    HookKind::OnInputOverride,
    HookKind::OnTick1Hz,
    HookKind::OnL2Prompt,
    HookKind::OnPromptSelected,
    HookKind::OnRadialSelected,
    HookKind::OnMenuAction,
    HookKind::OnCustomEvent,
    HookKind::OnWitnessAlert,
    HookKind::OnPreDeath,
    HookKind::OnConsequenceResolve,
    HookKind::OnHandoff,
    HookKind::OnGameTimer,
    HookKind::OnHotkey,
    HookKind::OnTickSim,
    HookKind::OnFrame,
    HookKind::OnGarmentStateChanged,
    HookKind::OnApproachFailed,
    HookKind::OnStateChanged,
    HookKind::OnRegionChanged,
    HookKind::OnTimeSkip,
    HookKind::OnConsoleCommand,
    HookKind::OnScenePreparing,
    HookKind::OnSceneNodeEntering,
    HookKind::OnOutfitChanged,
    HookKind::OnItemEquipped,
    HookKind::OnEntityStreamedIn,
    HookKind::OnCombatStateChanged,
    HookKind::OnActorWeaponChanged,
    HookKind::OnFallLanded,
    HookKind::OnRagdollChanged,
    HookKind::OnMenuOpen,
    HookKind::OnChoiceResolved,
    HookKind::OnQteFinished,
];

fn register_lua_sandbox_hooks(
    name: &str,
    plugin_id_hash: u64,
    shared: &Arc<Mutex<LuaPluginSandbox>>,
    dispatcher: &mut HookDispatcher,
) {
    let defined_hooks: Vec<HookKind> = {
        let Ok(guard) = shared.lock() else {
            return;
        };
        ALL_LUA_HOOK_KINDS
            .into_iter()
            .filter(|&kind| guard.has_hook_callback(kind))
            .collect()
    };

    for kind in defined_hooks {
        let sb = Arc::clone(shared);
        dispatcher.register(
            kind,
            name.to_string(),
            plugin_id_hash,
            0,
            Box::new(move |ev, ctx| {
                let guard = sb.lock().map_err(|_| SdkStatus::InternalError)?;
                guard.invoke_hook(ev, ctx)
            }),
        );
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

#[derive(Debug, Default)]
pub struct LoadedPluginSet {
    pub loaded: Vec<LoadedPluginRecord>,
    pub disabled: Vec<LoadedPluginRecord>,
    pub failures: Vec<PluginLoadFailure>,
    pub ui: UiRegistry,
    pub hotkeys: HotkeyRegistry,
    pub hotkey_conflicts: Vec<HotkeyConflict>,
    pub native_plugins: Vec<LoadedNativePlugin>,
    lua_slots: Vec<LuaPluginSlot>,
}

impl LoadedPluginSet {
    /// Drain committed dynamic UI updates produced by retained Lua plugins (for example,
    /// during `on_tick_1hz` or `on_scene_start` callbacks) into `target`.
    pub fn drain_lua_ui_into(&self, target: &mut UiRegistry) {
        for slot in &self.lua_slots {
            if let Ok(guard) = slot.sandbox.lock() {
                guard.drain_ui_into(target);
            }
        }
    }

    /// Drain committed dynamic menu tabs/items produced by retained Lua plugins into `target`.
    pub fn drain_lua_menu_into(&self, target: &mut MenuHost) {
        for slot in &self.lua_slots {
            if let Ok(guard) = slot.sandbox.lock() {
                guard.drain_menu_into(target);
            }
        }
    }

    /// Drain dynamic UI updates produced by retained native C-ABI plugins into `target`.
    pub fn drain_native_ui_into(&self, target: &mut UiRegistry) {
        for native in &self.native_plugins {
            native.drain_ui_into(target);
        }
    }

    /// Drain dynamic menu tabs/items produced by retained native C-ABI plugins into `target`.
    pub fn drain_native_menu_into(&self, target: &mut MenuHost) {
        for native in &self.native_plugins {
            native.drain_menu_into(target);
        }
    }

    /// Drain dynamic UI updates from both Lua and native plugins into `target`.
    pub fn drain_all_ui_into(&self, target: &mut UiRegistry) {
        self.drain_lua_ui_into(target);
        self.drain_native_ui_into(target);
    }

    /// Drain dynamic menu tabs/items from both Lua and native plugins into `target`.
    pub fn drain_all_menu_into(&self, target: &mut MenuHost) {
        self.drain_lua_menu_into(target);
        self.drain_native_menu_into(target);
    }

    pub fn set_address_table(&self, table: Arc<AddressLookupTable>) {
        for native in &self.native_plugins {
            native.set_address_table(Arc::clone(&table));
        }
    }

    pub fn drain_native_hotkeys_into(&self, target: &mut HotkeyRegistry) {
        for native in &self.native_plugins {
            native.drain_hotkeys_into(target);
        }
    }

    /// Invoke an exported Lua RPC function (`host.export`) by plugin id and export name.
    pub fn call_lua_export(
        &self,
        plugin_id: &str,
        export_name: &str,
        args_json: &str,
    ) -> Result<String, SdkStatus> {
        let Some(slot) = self.lua_slots.iter().find(|s| s.name == plugin_id) else {
            return Err(SdkStatus::NotFound);
        };
        let Ok(guard) = slot.sandbox.try_lock() else {
            return Err(SdkStatus::ReentrancyDenied);
        };
        guard.invoke_export(export_name, args_json)
    }

    /// Build a lightweight [`PluginExportRouter`] snapshot for routing `host.call_export` during hooks.
    pub fn export_router(&self) -> PluginExportRouter {
        PluginExportRouter {
            slots: self
                .lua_slots
                .iter()
                .map(|s| (s.name.clone(), Arc::clone(&s.sandbox)))
                .collect(),
        }
    }

    /// List all Lua plugins and their exported RPC function names.
    pub fn list_exports(&self) -> Vec<(String, Vec<String>)> {
        self.lua_slots
            .iter()
            .filter_map(|slot| {
                let guard = slot.sandbox.lock().ok()?;
                let names = guard.export_names();
                if names.is_empty() {
                    None
                } else {
                    Some((slot.name.clone(), names))
                }
            })
            .collect()
    }

    /// Evaluate a console Lua expression inside a named Lua plugin sandbox (or a fresh ephemeral REPL sandbox).
    pub fn eval_console_lua(
        &self,
        plugin_id: Option<&str>,
        expr: &str,
        ctx: &mut HookDispatchContext,
    ) -> Result<String, String> {
        if let Some(pid) = plugin_id {
            let Some(slot) = self.lua_slots.iter().find(|s| s.name == pid) else {
                return Err(format!("plugin `{pid}` not found"));
            };
            let guard = slot
                .sandbox
                .lock()
                .map_err(|_| "plugin sandbox lock poisoned".to_string())?;
            return guard.eval_console_expr(expr, ctx);
        }
        let repl = LuaPluginSandbox::new(
            "backlot_console_repl",
            DEFAULT_LUA_MEMORY_BYTES,
            DEFAULT_LUA_INSTRUCTION_BUDGET,
        )
        .map_err(|e| e.to_string())?;
        repl.eval_console_expr(expr, ctx)
    }

    /// Reload a single Lua plugin by name, preserving state via `on_reload_save()` /
    /// `on_reload_restore(state)` and rolling back cleanly if the modified script fails to load.
    pub fn reload_lua_plugin(
        &mut self,
        plugin_name: &str,
        dispatcher: &mut HookDispatcher,
        ui: &mut UiRegistry,
        menu: &mut MenuHost,
    ) -> PluginReloadOutcome {
        let Some(slot) = self.lua_slots.iter_mut().find(|s| s.name == plugin_name) else {
            return PluginReloadOutcome {
                plugin_name: plugin_name.to_string(),
                path: PathBuf::new(),
                succeeded: false,
                state_preserved: false,
                error: Some(format!("Lua plugin `{plugin_name}` not loaded")),
            };
        };
        reload_lua_slot(slot, dispatcher, ui, menu)
    }

    /// Poll all loaded Lua plugin script files for mtime changes and hot-reload modified scripts.
    pub fn poll_lua_hot_reload(
        &mut self,
        dispatcher: &mut HookDispatcher,
        ui: &mut UiRegistry,
        menu: &mut MenuHost,
    ) -> Vec<PluginReloadOutcome> {
        let mut outcomes = Vec::new();
        for slot in &mut self.lua_slots {
            let current_mtime = file_mtime(&slot.path);
            if current_mtime.is_some() && current_mtime != slot.last_modified {
                outcomes.push(reload_lua_slot(slot, dispatcher, ui, menu));
            }
        }
        outcomes
    }

    /// Unregister all loaded plugin hooks from `dispatcher` and drop retained libraries/sandboxes.
    pub fn unload(&mut self, dispatcher: &mut HookDispatcher) {
        for rec in &self.loaded {
            dispatcher.unregister_plugin(rec.plugin_id_hash);
        }
        self.native_plugins.clear();
        self.lua_slots.clear();
        self.loaded.clear();
        self.disabled.clear();
    }
}

fn reload_lua_slot(
    slot: &mut LuaPluginSlot,
    dispatcher: &mut HookDispatcher,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
) -> PluginReloadOutcome {
    let new_mtime = file_mtime(&slot.path);
    let source = match read_bounded_lua_script(&slot.path) {
        Ok(src) => src,
        Err(err) => {
            slot.last_modified = new_mtime;
            return PluginReloadOutcome {
                plugin_name: slot.name.clone(),
                path: slot.path.clone(),
                succeeded: false,
                state_preserved: false,
                error: Some(err),
            };
        }
    };

    let saved_state = slot
        .sandbox
        .lock()
        .ok()
        .and_then(|sb| sb.capture_reload_state());

    let plugin_dir = slot.path.parent().map(Path::to_path_buf);
    let mut next = match LuaPluginSandbox::with_plugin_dir_and_config(
        slot.name.clone(),
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
        plugin_dir,
        slot.config.clone(),
    ) {
        Ok(sb) => sb,
        Err(err) => {
            slot.last_modified = new_mtime;
            return PluginReloadOutcome {
                plugin_name: slot.name.clone(),
                path: slot.path.clone(),
                succeeded: false,
                state_preserved: false,
                error: Some(err.to_string()),
            };
        }
    };
    next.set_allow_on_frame(slot.allow_on_frame);
    if let Err(err) = next.load_script(&source) {
        // Keep the existing running sandbox intact on syntax/runtime error!
        slot.last_modified = new_mtime;
        return PluginReloadOutcome {
            plugin_name: slot.name.clone(),
            path: slot.path.clone(),
            succeeded: false,
            state_preserved: false,
            error: Some(err.to_string()),
        };
    }

    let mut state_preserved = false;
    if let Some(ref json) = saved_state {
        if next.restore_reload_state(json).is_ok() {
            state_preserved = true;
        }
    }

    next.drain_ui_into(ui);
    next.drain_menu_into(menu);

    let shared = Arc::new(Mutex::new(next));
    dispatcher.unregister_plugin(slot.plugin_id_hash);
    register_lua_sandbox_hooks(&slot.name, slot.plugin_id_hash, &shared, dispatcher);
    slot.sandbox = shared;
    slot.last_modified = new_mtime;

    PluginReloadOutcome {
        plugin_name: slot.name.clone(),
        path: slot.path.clone(),
        succeeded: true,
        state_preserved,
        error: None,
    }
}

fn native_lib_ext() -> &'static str {
    if cfg!(target_os = "macos") {
        "dylib"
    } else if cfg!(target_os = "windows") {
        "dll"
    } else {
        "so"
    }
}

fn classify_plugin_path(path: &Path) -> Option<PluginKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if ext == "lua" {
        Some(PluginKind::Lua54)
    } else if ext == native_lib_ext() {
        Some(PluginKind::NativeCAbi)
    } else {
        None
    }
}

fn classify_manifest_kind(manifest: &PluginManifest, entry_path: &Path) -> Option<PluginKind> {
    if let Some(ref k) = manifest.kind {
        let lower = k.to_ascii_lowercase();
        if lower == "lua" || lower == "lua54" {
            return Some(PluginKind::Lua54);
        }
        if lower == "native" || lower == "cabi" {
            return Some(PluginKind::NativeCAbi);
        }
    }
    classify_plugin_path(entry_path)
}

/// Discover `.lua` scripts and platform native plugin binaries in `dir` and immediate
/// subdirectories (`depth <= 1`), sorted deterministically. Returns `Ok(vec![])` if
/// `dir` does not exist.
pub fn discover_plugin_paths(dir: &Path) -> std::io::Result<Vec<(PathBuf, PluginKind)>> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_file() {
            if let Some(kind) = classify_plugin_path(&path) {
                found.push((path, kind));
            }
        } else if file_type.is_dir() {
            for sub in fs::read_dir(&path)? {
                let sub = sub?;
                if sub.file_type()?.is_file() {
                    let sub_path = sub.path();
                    if let Some(kind) = classify_plugin_path(&sub_path) {
                        found.push((sub_path, kind));
                    }
                }
            }
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

fn lua_plugin_name(dir: &Path, path: &Path) -> String {
    path.strip_prefix(dir)
        .ok()
        .map(|rel| rel.with_extension("").to_string_lossy().replace('\\', "/"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("lua_plugin")
                .to_string()
        })
}

fn read_bounded_lua_script(path: &Path) -> Result<String, String> {
    let file = fs::File::open(path).map_err(|e| format!("failed to open script: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("failed to stat script: {e}"))?;
    if meta.len() > MAX_LUA_SCRIPT_BYTES as u64 {
        return Err(format!(
            "script exceeds maximum allowed size ({MAX_LUA_SCRIPT_BYTES} bytes)"
        ));
    }
    let mut buf = Vec::new();
    file.take((MAX_LUA_SCRIPT_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read script: {e}"))?;
    if buf.len() > MAX_LUA_SCRIPT_BYTES {
        return Err(format!(
            "script exceeds maximum allowed size ({MAX_LUA_SCRIPT_BYTES} bytes)"
        ));
    }
    String::from_utf8(buf).map_err(|e| format!("script is not valid UTF-8: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn load_lua_plugin(
    dir: &Path,
    path: &Path,
    name_override: Option<String>,
    config: BTreeMap<String, String>,
    allow_on_frame: bool,
    dispatcher: &mut HookDispatcher,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
) -> Result<(LoadedPluginRecord, LuaPluginSlot), String> {
    let name = name_override.unwrap_or_else(|| lua_plugin_name(dir, path));
    let source = read_bounded_lua_script(path)?;
    let plugin_dir = path.parent().map(Path::to_path_buf);
    let mut sandbox = LuaPluginSandbox::with_plugin_dir_and_config(
        name.clone(),
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
        plugin_dir,
        config.clone(),
    )
    .map_err(|e| e.to_string())?;
    sandbox.set_allow_on_frame(allow_on_frame);
    sandbox.load_script(&source).map_err(|e| e.to_string())?;
    sandbox.drain_ui_into(ui);
    sandbox.drain_menu_into(menu);

    let plugin_id_hash = sandbox.plugin_id_hash();
    let shared = Arc::new(Mutex::new(sandbox));
    register_lua_sandbox_hooks(&name, plugin_id_hash, &shared, dispatcher);

    let slot = LuaPluginSlot {
        name: name.clone(),
        plugin_id_hash,
        path: path.to_path_buf(),
        config,
        allow_on_frame,
        last_modified: file_mtime(path),
        sandbox: shared,
    };

    Ok((
        LoadedPluginRecord {
            name,
            path: path.to_path_buf(),
            kind: PluginKind::Lua54,
            plugin_id_hash,
            display_name: None,
            version: None,
            author: None,
            description: None,
        },
        slot,
    ))
}

/// Fault-isolated automatic loader for `/plugins` directories. Invalid or failing scripts
/// and native binaries are recorded in `failures` while remaining plugins still load.
pub fn load_plugins_from_dir(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
) -> std::io::Result<LoadedPluginSet> {
    let mut menu = MenuHost::new();
    let overrides = BTreeMap::new();
    load_plugins_from_dir_with_config(dir, dispatcher, &mut menu, &overrides)
}

/// Fault-isolated automatic loader for `/plugins` directories with `plugin.toml` dependency
/// sorting, per-plugin config overrides, and `MenuHost` wiring.
pub fn load_plugins_from_dir_with_config(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
) -> std::io::Result<LoadedPluginSet> {
    let disabled = BTreeSet::new();
    load_plugins_from_dir_with_overrides(dir, dispatcher, menu, config_overrides, &disabled)
}

/// Fault-isolated automatic loader for `/plugins` directories with `plugin.toml` dependency
/// sorting, per-plugin config overrides, `disabled_plugins` filtering, and `MenuHost` wiring.
pub fn load_plugins_from_dir_with_overrides(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
    disabled_plugins: &BTreeSet<String>,
) -> std::io::Result<LoadedPluginSet> {
    let mut set = LoadedPluginSet::default();
    if !dir.exists() {
        return Ok(set);
    }

    let mut unmanifested: Vec<(PathBuf, PluginKind)> = Vec::new();
    let mut manifested: Vec<(PluginManifest, (PathBuf, PluginKind))> = Vec::new();

    let mut root_entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<Vec<_>, _>>()?;
    root_entries.sort_by_key(|e| e.path());

    for entry in root_entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_file() {
            if let Some(kind) = classify_plugin_path(&path) {
                unmanifested.push((path, kind));
            }
        } else if file_type.is_dir() {
            let manifest_path = path.join("plugin.toml");
            if manifest_path.is_file() {
                match load_plugin_manifest_bounded(&manifest_path) {
                    Ok(manifest) => {
                        let entry_path = path.join(&manifest.entry);
                        if let Some(kind) = classify_manifest_kind(&manifest, &entry_path) {
                            manifested.push((manifest, (entry_path, kind)));
                        } else {
                            set.failures.push(PluginLoadFailure {
                                path: entry_path,
                                kind: PluginKind::Lua54,
                                error: "unable to determine plugin kind from plugin.toml entry"
                                    .into(),
                            });
                        }
                    }
                    Err(err) => {
                        set.failures.push(PluginLoadFailure {
                            path: manifest_path,
                            kind: PluginKind::Lua54,
                            error: err.to_string(),
                        });
                    }
                }
            } else {
                let mut subs: Vec<_> = fs::read_dir(&path)?.collect::<Result<Vec<_>, _>>()?;
                subs.sort_by_key(|e| e.path());
                for sub in subs {
                    if sub.file_type()?.is_file() {
                        let sub_path = sub.path();
                        if let Some(kind) = classify_plugin_path(&sub_path) {
                            unmanifested.push((sub_path, kind));
                        }
                    }
                }
            }
        }
    }

    let (sorted_manifested, rejected) = sort_manifested_plugins(manifested);
    for (id, reason) in rejected {
        set.failures.push(PluginLoadFailure {
            path: dir.join(id),
            kind: PluginKind::Lua54,
            error: reason,
        });
    }

    // Load dependency-sorted manifested plugins first, then unmanifested plugins.
    for (manifest, (entry_path, kind)) in sorted_manifested {
        if disabled_plugins.contains(&manifest.id) {
            set.disabled.push(LoadedPluginRecord {
                name: manifest.id.clone(),
                path: entry_path,
                kind,
                plugin_id_hash: backlot_bridge::hash_canonical_str(&manifest.id),
                display_name: Some(manifest.name.clone()),
                version: Some(manifest.version.clone()),
                author: manifest.author.clone(),
                description: manifest.description.clone(),
            });
            continue;
        }
        let mut merged_config = manifest.default_config.clone();
        if let Some(ovr) = config_overrides.get(&manifest.id) {
            for (k, v) in ovr {
                merged_config.insert(k.clone(), v.clone());
            }
        }
        match kind {
            PluginKind::Lua54 => {
                let allow_on_frame = manifest.has_capability(CAPABILITY_ON_FRAME);
                match load_lua_plugin(
                    dir,
                    &entry_path,
                    Some(manifest.id.clone()),
                    merged_config,
                    allow_on_frame,
                    dispatcher,
                    &mut set.ui,
                    menu,
                ) {
                    Ok((mut record, sandbox)) => {
                        record.display_name = Some(manifest.name.clone());
                        record.version = Some(manifest.version.clone());
                        record.author = manifest.author.clone();
                        record.description = manifest.description.clone();
                        let plugin_hash = record.plugin_id_hash;
                        if let Some(plugin_folder) = entry_path.parent() {
                            let menu_toml = plugin_folder.join("menu.toml");
                            if menu_toml.is_file() {
                                match load_menu_manifest_bounded(&menu_toml) {
                                    Ok(mm) => {
                                        let conflicts = apply_menu_manifest(
                                            &manifest.id,
                                            plugin_hash,
                                            &mm,
                                            menu,
                                            &mut set.hotkeys,
                                        );
                                        set.hotkey_conflicts.extend(conflicts);
                                    }
                                    Err(err) => set.failures.push(PluginLoadFailure {
                                        path: menu_toml,
                                        kind,
                                        error: err.to_string(),
                                    }),
                                }
                            }
                        }
                        set.loaded.push(record);
                        set.lua_slots.push(sandbox);
                    }
                    Err(error) => set.failures.push(PluginLoadFailure {
                        path: entry_path,
                        kind,
                        error,
                    }),
                }
            }
            PluginKind::NativeCAbi => {
                match load_native_plugin_full(
                    &entry_path,
                    &mut set.ui,
                    menu,
                    dispatcher,
                    merged_config,
                ) {
                    Ok(plugin) => {
                        let summary = plugin.summary();
                        let plugin_hash = summary.plugin_id_hash;
                        let plugin_name = summary.name.clone();
                        plugin.drain_hotkeys_into(&mut set.hotkeys);
                        if let Some(plugin_folder) = entry_path.parent() {
                            let menu_toml = plugin_folder.join("menu.toml");
                            if menu_toml.is_file() {
                                match load_menu_manifest_bounded(&menu_toml) {
                                    Ok(mm) => {
                                        let conflicts = apply_menu_manifest(
                                            &manifest.id,
                                            plugin_hash,
                                            &mm,
                                            menu,
                                            &mut set.hotkeys,
                                        );
                                        set.hotkey_conflicts.extend(conflicts);
                                    }
                                    Err(err) => set.failures.push(PluginLoadFailure {
                                        path: menu_toml,
                                        kind,
                                        error: err.to_string(),
                                    }),
                                }
                            }
                        }
                        set.loaded.push(LoadedPluginRecord {
                            name: plugin_name,
                            path: entry_path,
                            kind,
                            plugin_id_hash: plugin_hash,
                            display_name: Some(manifest.name.clone()),
                            version: Some(manifest.version.clone()),
                            author: manifest.author.clone(),
                            description: manifest.description.clone(),
                        });
                        set.native_plugins.push(plugin);
                    }
                    Err(err) => set.failures.push(PluginLoadFailure {
                        path: entry_path,
                        kind,
                        error: err.to_string(),
                    }),
                }
            }
        }
    }

    for (path, kind) in unmanifested {
        match kind {
            PluginKind::Lua54 => {
                let name = lua_plugin_name(dir, &path);
                if disabled_plugins.contains(&name) {
                    set.disabled.push(LoadedPluginRecord {
                        plugin_id_hash: backlot_bridge::hash_canonical_str(&name),
                        name,
                        path,
                        kind,
                        display_name: None,
                        version: None,
                        author: None,
                        description: None,
                    });
                    continue;
                }
                let cfg = config_overrides.get(&name).cloned().unwrap_or_default();
                match load_lua_plugin(dir, &path, None, cfg, false, dispatcher, &mut set.ui, menu) {
                    Ok((record, sandbox)) => {
                        set.loaded.push(record);
                        set.lua_slots.push(sandbox);
                    }
                    Err(error) => set.failures.push(PluginLoadFailure { path, kind, error }),
                }
            }
            PluginKind::NativeCAbi => {
                let cfg = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|stem| config_overrides.get(stem))
                    .cloned()
                    .unwrap_or_default();
                match load_native_plugin_full(&path, &mut set.ui, menu, dispatcher, cfg) {
                    Ok(plugin) => {
                        let summary = plugin.summary();
                        set.loaded.push(LoadedPluginRecord {
                            name: summary.name.clone(),
                            path,
                            kind,
                            plugin_id_hash: summary.plugin_id_hash,
                            display_name: None,
                            version: None,
                            author: None,
                            description: None,
                        });
                        set.native_plugins.push(plugin);
                    }
                    Err(err) => set.failures.push(PluginLoadFailure {
                        path,
                        kind,
                        error: err.to_string(),
                    }),
                }
            }
        }
    }

    Ok(set)
}
