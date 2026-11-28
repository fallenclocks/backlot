use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{
    abi::{HookKind, SdkStatus},
    hooks::HookDispatcher,
    loader::{load_native_plugin_retained, LoadedNativePlugin},
    lua_sandbox::{
        LuaPluginSandbox, DEFAULT_LUA_INSTRUCTION_BUDGET, DEFAULT_LUA_MEMORY_BYTES,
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
    pub ui: UiRegistry,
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

fn load_lua_plugin(
    dir: &Path,
    path: &Path,
    dispatcher: &mut HookDispatcher,
    ui: &mut UiRegistry,
) -> Result<(LoadedPluginRecord, Arc<Mutex<LuaPluginSandbox>>), String> {
    let name = lua_plugin_name(dir, path);
    let source = read_bounded_lua_script(path)?;
    let sandbox =
        LuaPluginSandbox::new(name.clone(), DEFAULT_LUA_MEMORY_BYTES, DEFAULT_LUA_INSTRUCTION_BUDGET)
            .map_err(|e| e.to_string())?;
    sandbox.load_script(&source).map_err(|e| e.to_string())?;
    sandbox.drain_ui_into(ui);

    let plugin_id_hash = sandbox.plugin_id_hash();
    let shared = Arc::new(Mutex::new(sandbox));
    for kind in [
        HookKind::OnSceneStart,
        HookKind::OnSceneEnd,
        HookKind::OnInputOverride,
        HookKind::OnTick1Hz,
        HookKind::OnL2Prompt,
    ] {
        let sb = Arc::clone(&shared);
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
    let paths = discover_plugin_paths(dir)?;
    let mut set = LoadedPluginSet::default();

    for (path, kind) in paths {
        match kind {
            PluginKind::Lua54 => match load_lua_plugin(dir, &path, dispatcher, &mut set.ui) {
                Ok((record, sandbox)) => {
                    set.loaded.push(record);
                    set.lua_sandboxes.push(sandbox);
                }
                Err(error) => set.failures.push(PluginLoadFailure { path, kind, error }),
            },
            PluginKind::NativeCAbi => match load_native_plugin_retained(&path, &mut set.ui) {
                Ok(plugin) => {
                    let summary = plugin.summary();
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
            },
        }
    }

    Ok(set)
}
