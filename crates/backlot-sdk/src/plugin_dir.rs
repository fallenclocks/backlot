use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use backlot_menu::{DevConsoleState, HotkeyConflict, HotkeyRegistry, MenuHost};

use crate::{
    abi::{HookKind, SdkStatus},
    hooks::{AddressLookupTable, HookDispatcher},
    loader::{load_native_plugin_with_env_and_rpc, LoadedNativePlugin},
    lua_sandbox::{
        LuaPluginSandbox, PluginLogEntry, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
    },
    menu_manifest::{apply_menu_manifest, load_menu_manifest_bounded},
    plugin_manifest::{
        load_plugin_manifest_bounded, sort_manifested_plugins, PluginManifest, CAPABILITY_ON_FRAME,
    },
    rpc::RpcRegistry,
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
}

#[derive(Debug, Clone)]
pub struct PluginLoadFailure {
    pub path: PathBuf,
    pub kind: PluginKind,
    pub error: String,
}

#[derive(Debug, Default)]
pub struct LoadedPluginSet {
    pub loaded: Vec<LoadedPluginRecord>,
    pub failures: Vec<PluginLoadFailure>,
    pub load_logs: Vec<PluginLogEntry>,
    pub ui: UiRegistry,
    pub hotkeys: HotkeyRegistry,
    pub hotkey_conflicts: Vec<HotkeyConflict>,
    pub native_plugins: Vec<LoadedNativePlugin>,
    lua_sandboxes: Vec<Arc<Mutex<LuaPluginSandbox>>>,
}

impl LoadedPluginSet {
    /// Drain committed dynamic UI updates produced by retained Lua plugins (for example,
    /// during `on_tick_1hz` or `on_scene_start` callbacks) into `target`.
    pub fn drain_lua_ui_into(&self, target: &mut UiRegistry) {
        for sandbox in &self.lua_sandboxes {
            if let Ok(guard) = sandbox.lock() {
                guard.drain_ui_into(target);
            }
        }
    }

    /// Drain committed dynamic menu tabs/items produced by retained Lua plugins into `target`.
    pub fn drain_lua_menu_into(&self, target: &mut MenuHost) {
        for sandbox in &self.lua_sandboxes {
            if let Ok(guard) = sandbox.lock() {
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

    /// Drain non-transactional `host.log(...)` messages emitted by retained Lua sandboxes.
    pub fn drain_lua_logs(&self) -> Vec<PluginLogEntry> {
        let mut out = Vec::new();
        for sandbox in &self.lua_sandboxes {
            if let Ok(guard) = sandbox.lock() {
                out.extend(guard.drain_logs());
            }
        }
        out
    }

    /// Drain committed `m.command` and `m.console` entries from retained Lua sandboxes.
    pub fn drain_lua_console_into(&self, target: &mut DevConsoleState) {
        for sandbox in &self.lua_sandboxes {
            if let Ok(guard) = sandbox.lock() {
                guard.drain_console_into(target);
            }
        }
    }

    pub fn drain_rpc_exports_into(&self, rpc: &RpcRegistry) {
        for sandbox in &self.lua_sandboxes {
            LuaPluginSandbox::bind_rpc_exports(sandbox, rpc);
        }
    }

    /// Unregister all loaded plugin hooks from `dispatcher` and drop retained libraries/sandboxes.
    pub fn unload(&mut self, dispatcher: &mut HookDispatcher) {
        for rec in &self.loaded {
            dispatcher.unregister_plugin(rec.plugin_id_hash);
        }
        self.native_plugins.clear();
        self.lua_sandboxes.clear();
        self.loaded.clear();
    }

    /// Unload only Lua 5.4 plugins (preserving loaded native C-ABI DLL/SO modules intact) and
    /// return their owner hashes so the runtime host can release UI, menu, RPC, hotkey, and lease state.
    pub fn drain_lua_plugins_for_unload(&mut self, dispatcher: &mut HookDispatcher) -> Vec<u64> {
        let mut removed_hashes = Vec::new();
        for rec in &self.loaded {
            if rec.kind == PluginKind::Lua54 {
                dispatcher.unregister_plugin(rec.plugin_id_hash);
                removed_hashes.push(rec.plugin_id_hash);
            }
        }
        self.lua_sandboxes.clear();
        self.loaded.retain(|rec| rec.kind != PluginKind::Lua54);
        self.failures.retain(|f| f.kind != PluginKind::Lua54);
        removed_hashes
    }
}

/// Filter options controlling which plugin kinds or IDs [`load_plugins_from_dir_filtered`] loads.
#[derive(Debug, Clone)]
pub struct PluginLoadFilter {
    pub include_lua: bool,
    pub include_native: bool,
    pub skip_ids: BTreeSet<String>,
}

impl Default for PluginLoadFilter {
    fn default() -> Self {
        Self {
            include_lua: true,
            include_native: true,
            skip_ids: BTreeSet::new(),
        }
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
    rpc: Arc<RpcRegistry>,
    mod_storage_root: Option<&Path>,
    dispatcher: &mut HookDispatcher,
    ui: &mut UiRegistry,
    menu: &mut MenuHost,
    hotkeys: &mut HotkeyRegistry,
    load_logs: &mut Vec<PluginLogEntry>,
) -> Result<(LoadedPluginRecord, Arc<Mutex<LuaPluginSandbox>>), String> {
    let name = name_override.unwrap_or_else(|| lua_plugin_name(dir, path));
    let source = read_bounded_lua_script(path)?;
    let plugin_dir = path.parent().map(Path::to_path_buf);
    let mut sandbox = LuaPluginSandbox::with_plugin_dir_config_rpc_and_storage(
        name.clone(),
        DEFAULT_LUA_MEMORY_BYTES,
        DEFAULT_LUA_INSTRUCTION_BUDGET,
        plugin_dir,
        config,
        Arc::clone(&rpc),
        mod_storage_root.map(Path::to_path_buf),
    )
    .map_err(|e| e.to_string())?;
    sandbox.set_allow_on_frame(allow_on_frame);
    let load_res = sandbox.load_script(&source);
    load_logs.extend(sandbox.drain_logs());
    load_res.map_err(|e| e.to_string())?;
    sandbox.drain_ui_into(ui);
    sandbox.drain_menu_into(menu);
    sandbox.drain_hotkeys_into(hotkeys);

    let plugin_id_hash = sandbox.plugin_id_hash();
    let defined_hooks: Vec<HookKind> = [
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
        HookKind::OnActorDamaged,
        HookKind::OnMeleeImpact,
        HookKind::OnWeaponFired,
        HookKind::OnEntityCreated,
        HookKind::OnEntityRemoved,
        HookKind::OnShockingEvent,
        HookKind::OnPhysicalImpact,
        HookKind::OnWorldEvent,
    ]
    .into_iter()
    .filter(|&kind| sandbox.has_hook_callback(kind))
    .collect();

    let shared = Arc::new(Mutex::new(sandbox));
    LuaPluginSandbox::bind_rpc_exports(&shared, &rpc);
    for kind in defined_hooks {
        let sb = Arc::clone(&shared);
        if matches!(
            kind,
            HookKind::OnActorDamaged
                | HookKind::OnMeleeImpact
                | HookKind::OnWeaponFired
                | HookKind::OnShockingEvent
        ) {
            dispatcher.register_mutable(
                kind,
                name.clone(),
                plugin_id_hash,
                0,
                Box::new(move |ev, ctx| {
                    let guard = sb.lock().map_err(|_| SdkStatus::InternalError)?;
                    guard.invoke_mutable_hook(ev, ctx)
                }),
            );
        } else {
            dispatcher.register(
                kind,
                name.clone(),
                plugin_id_hash,
                0,
                Box::new(move |ev, ctx| {
                    let guard = sb.lock().map_err(|_| SdkStatus::InternalError)?;
                    guard.invoke_hook(ev, ctx)
                }),
            );
        }
    }

    Ok((
        LoadedPluginRecord {
            name,
            path: path.to_path_buf(),
            kind: PluginKind::Lua54,
            plugin_id_hash,
        },
        shared,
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
    load_plugins_from_dir_with_env(
        dir,
        dispatcher,
        menu,
        config_overrides,
        Arc::new(AddressLookupTable::default()),
    )
}

/// Fault-isolated automatic loader for `/plugins` directories with `plugin.toml` dependency
/// sorting, per-plugin config overrides, `MenuHost` wiring, and a pre-populated `address_table`
/// available inside native plugins' `plugin_init`.
pub fn load_plugins_from_dir_with_env(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
    address_table: Arc<AddressLookupTable>,
) -> std::io::Result<LoadedPluginSet> {
    load_plugins_from_dir_with_env_and_rpc(
        dir,
        dispatcher,
        menu,
        config_overrides,
        address_table,
        Arc::new(RpcRegistry::new()),
    )
}

/// Fault-isolated automatic loader for `/plugins` directories sharing `address_table` and `rpc`.
pub fn load_plugins_from_dir_with_env_and_rpc(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
    address_table: Arc<AddressLookupTable>,
    rpc: Arc<RpcRegistry>,
) -> std::io::Result<LoadedPluginSet> {
    load_plugins_from_dir_with_storage(
        dir,
        dispatcher,
        menu,
        config_overrides,
        address_table,
        rpc,
        None,
    )
}

/// Fault-isolated automatic loader for `/plugins` directories sharing `address_table`, `rpc`, and
/// persistent per-mod `mod_storage_root` (`<data_root>/user/mods`).
pub fn load_plugins_from_dir_with_storage(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
    address_table: Arc<AddressLookupTable>,
    rpc: Arc<RpcRegistry>,
    mod_storage_root: Option<&Path>,
) -> std::io::Result<LoadedPluginSet> {
    load_plugins_from_dir_filtered(
        dir,
        dispatcher,
        menu,
        config_overrides,
        address_table,
        rpc,
        mod_storage_root,
        &PluginLoadFilter::default(),
    )
}

/// Filtered variant of [`load_plugins_from_dir_with_storage`] used for Safe Mode, mod bisection,
/// and hot-reloading Lua scripts without unloading native C-ABI DLLs.
#[allow(clippy::too_many_arguments)]
pub fn load_plugins_from_dir_filtered(
    dir: &Path,
    dispatcher: &mut HookDispatcher,
    menu: &mut MenuHost,
    config_overrides: &BTreeMap<String, BTreeMap<String, String>>,
    address_table: Arc<AddressLookupTable>,
    rpc: Arc<RpcRegistry>,
    mod_storage_root: Option<&Path>,
    filter: &PluginLoadFilter,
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
        if filter.skip_ids.contains(&manifest.id) {
            continue;
        }
        let mut merged_config = manifest.default_config.clone();
        if let Some(ovr) = config_overrides.get(&manifest.id) {
            for (k, v) in ovr {
                merged_config.insert(k.clone(), v.clone());
            }
        }
        match kind {
            PluginKind::Lua54 if filter.include_lua => {
                let allow_on_frame = manifest.has_capability(CAPABILITY_ON_FRAME);
                let prev_conflicts = set.hotkeys.conflicts().len();
                match load_lua_plugin(
                    dir,
                    &entry_path,
                    Some(manifest.id.clone()),
                    merged_config,
                    allow_on_frame,
                    Arc::clone(&rpc),
                    mod_storage_root,
                    dispatcher,
                    &mut set.ui,
                    menu,
                    &mut set.hotkeys,
                    &mut set.load_logs,
                ) {
                    Ok((record, sandbox)) => {
                        set.hotkey_conflicts
                            .extend(set.hotkeys.conflicts()[prev_conflicts..].iter().cloned());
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
                        set.lua_sandboxes.push(sandbox);
                    }
                    Err(error) => set.failures.push(PluginLoadFailure {
                        path: entry_path,
                        kind,
                        error,
                    }),
                }
            }
            PluginKind::NativeCAbi if filter.include_native => {
                let prev_conflicts = set.hotkeys.conflicts().len();
                match load_native_plugin_with_env_and_rpc(
                    &entry_path,
                    &mut set.ui,
                    menu,
                    dispatcher,
                    merged_config,
                    Arc::clone(&address_table),
                    Arc::clone(&rpc),
                ) {
                    Ok(plugin) => {
                        let summary = plugin.summary();
                        let plugin_hash = summary.plugin_id_hash;
                        let plugin_name = summary.name.clone();
                        plugin.drain_hotkeys_into(&mut set.hotkeys);
                        set.hotkey_conflicts
                            .extend(set.hotkeys.conflicts()[prev_conflicts..].iter().cloned());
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
            PluginKind::Lua54 | PluginKind::NativeCAbi => {}
        }
    }

    for (path, kind) in unmanifested {
        match kind {
            PluginKind::Lua54 if filter.include_lua => {
                let name = lua_plugin_name(dir, &path);
                if filter.skip_ids.contains(&name) {
                    continue;
                }
                let cfg = config_overrides.get(&name).cloned().unwrap_or_default();
                let prev_conflicts = set.hotkeys.conflicts().len();
                match load_lua_plugin(
                    dir,
                    &path,
                    None,
                    cfg,
                    false,
                    Arc::clone(&rpc),
                    mod_storage_root,
                    dispatcher,
                    &mut set.ui,
                    menu,
                    &mut set.hotkeys,
                    &mut set.load_logs,
                ) {
                    Ok((record, sandbox)) => {
                        set.hotkey_conflicts
                            .extend(set.hotkeys.conflicts()[prev_conflicts..].iter().cloned());
                        set.loaded.push(record);
                        set.lua_sandboxes.push(sandbox);
                    }
                    Err(error) => set.failures.push(PluginLoadFailure { path, kind, error }),
                }
            }
            PluginKind::NativeCAbi if filter.include_native => {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default();
                if filter.skip_ids.contains(stem) {
                    continue;
                }
                let cfg = config_overrides.get(stem).cloned().unwrap_or_default();
                let prev_conflicts = set.hotkeys.conflicts().len();
                match load_native_plugin_with_env_and_rpc(
                    &path,
                    &mut set.ui,
                    menu,
                    dispatcher,
                    cfg,
                    Arc::clone(&address_table),
                    Arc::clone(&rpc),
                ) {
                    Ok(plugin) => {
                        let summary = plugin.summary();
                        plugin.drain_hotkeys_into(&mut set.hotkeys);
                        set.hotkey_conflicts
                            .extend(set.hotkeys.conflicts()[prev_conflicts..].iter().cloned());
                        set.loaded.push(LoadedPluginRecord {
                            name: summary.name.clone(),
                            path,
                            kind,
                            plugin_id_hash: summary.plugin_id_hash,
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
            PluginKind::Lua54 | PluginKind::NativeCAbi => {}
        }
    }

    Ok(set)
}
