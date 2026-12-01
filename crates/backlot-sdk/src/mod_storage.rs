use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use backlot_bridge::write_file_atomic;
use thiserror::Error;

/// Maximum settings keys permitted inside one plugin's `settings.toml`.
pub const MAX_SETTINGS_KEYS: usize = 256;
/// Maximum byte length for a single settings key.
pub const MAX_SETTING_KEY_LEN: usize = 128;
/// Maximum byte length for a single string setting value.
pub const MAX_SETTING_STR_LEN: usize = 4096;
/// Maximum byte size permitted for sandboxed `read_mod_file` / `write_mod_file` files (`1 MiB`).
pub const MAX_MOD_FILE_BYTES: usize = 1024 * 1024;

/// Errors returned by [`ModSettingsStore`].
#[derive(Debug, Error)]
pub enum ModStorageError {
    #[error("invalid key `{0}`")]
    InvalidKey(String),
    #[error("mod settings capacity exceeded (max {MAX_SETTINGS_KEYS} keys)")]
    CapacityExceeded,
    #[error("invalid mod-relative file path `{0}`: {1}")]
    InvalidPath(String, &'static str),
    #[error("mod file exceeds max allowed size of {MAX_MOD_FILE_BYTES} bytes")]
    FileTooLarge,
    #[error("TOML serialization/deserialization error: {0}")]
    Toml(String),
    #[error("mod storage I/O failure: {0}")]
    Io(#[from] io::Error),
}

/// Sanitize a plugin identifier into a flat, safe lowercase ASCII directory slug (`[a-z0-9._-]`).
pub fn sanitize_mod_dir_name(plugin_id: &str) -> String {
    let mut slug = String::with_capacity(plugin_id.len().min(96));
    for ch in plugin_id.trim().chars().take(96) {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            slug.push(ch.to_ascii_lowercase());
        } else {
            slug.push('_');
        }
    }
    while slug.contains("..") {
        slug = slug.replace("..", "_");
    }
    let trimmed = slug.trim_matches(|c| c == '.' || c == '_');
    if trimmed.is_empty() {
        "default_mod".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Strictly validate that `rel_path` stays inside the plugin's sandboxed `files/` directory.
pub fn validate_mod_rel_path(rel_path: &str) -> Result<PathBuf, ModStorageError> {
    if rel_path.is_empty() {
        return Err(ModStorageError::InvalidPath(
            rel_path.to_string(),
            "path must not be empty",
        ));
    }
    if rel_path.contains('\0') {
        return Err(ModStorageError::InvalidPath(
            rel_path.to_string(),
            "NUL byte disallowed",
        ));
    }
    if rel_path.starts_with('/') || rel_path.starts_with('\\') {
        return Err(ModStorageError::InvalidPath(
            rel_path.to_string(),
            "absolute paths are disallowed",
        ));
    }
    let normalized = rel_path.replace('\\', "/");
    if normalized.as_bytes().get(1) == Some(&b':') {
        return Err(ModStorageError::InvalidPath(
            rel_path.to_string(),
            "Windows drive prefixes are disallowed",
        ));
    }
    let mut out = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            return Err(ModStorageError::InvalidPath(
                rel_path.to_string(),
                "empty or `.` path segment disallowed",
            ));
        }
        if seg == ".." {
            return Err(ModStorageError::InvalidPath(
                rel_path.to_string(),
                "parent directory traversal (`..`) disallowed",
            ));
        }
        let p = Path::new(seg);
        match p.components().next() {
            Some(Component::Normal(_)) if p.components().count() == 1 => out.push(seg),
            _ => {
                return Err(ModStorageError::InvalidPath(
                    rel_path.to_string(),
                    "invalid path component",
                ));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Err(ModStorageError::InvalidPath(
            rel_path.to_string(),
            "path resolves empty",
        ));
    }
    Ok(out)
}

/// Per-mod persistent `settings.toml` and sandboxed `files/` I/O store (`<data_root>/user/mods/<slug>/`).
#[derive(Debug, Clone, Default)]
pub struct ModSettingsStore {
    settings_path: Option<PathBuf>,
    files_root: Option<PathBuf>,
    values: BTreeMap<String, toml::Value>,
    mem_files: BTreeMap<String, String>,
}

impl ModSettingsStore {
    /// Construct an isolated in-memory store (used when `storage_root` is omitted in unit tests).
    pub fn new_in_memory() -> Self {
        Self::default()
    }

    /// Open (or create on save) `<storage_root>/<slug>/settings.toml` and `<storage_root>/<slug>/files/`.
    pub fn open_for_plugin(storage_root: &Path, plugin_id: &str) -> Result<Self, ModStorageError> {
        let slug = sanitize_mod_dir_name(plugin_id);
        let mod_root = storage_root.join(slug);
        let settings_path = mod_root.join("settings.toml");
        let files_root = mod_root.join("files");

        let mut values = BTreeMap::new();
        if settings_path.is_file() {
            let meta = fs::metadata(&settings_path)?;
            if meta.len() > MAX_MOD_FILE_BYTES as u64 {
                return Err(ModStorageError::FileTooLarge);
            }
            let raw = fs::read_to_string(&settings_path)?;
            if !raw.trim().is_empty() {
                let parsed: BTreeMap<String, toml::Value> = toml::from_str(&raw)
                    .map_err(|e| ModStorageError::Toml(e.to_string()))?;
                values = parsed.into_iter().take(MAX_SETTINGS_KEYS).collect();
            }
        }

        Ok(Self {
            settings_path: Some(settings_path),
            files_root: Some(files_root),
            values,
            mem_files: BTreeMap::new(),
        })
    }

    pub fn settings_path(&self) -> Option<&Path> {
        self.settings_path.as_deref()
    }

    pub fn get(&self, key: &str) -> Option<&toml::Value> {
        self.values.get(key)
    }

    pub fn remove(&mut self, key: &str) -> Result<bool, ModStorageError> {
        if key.is_empty() || key.len() > MAX_SETTING_KEY_LEN {
            return Err(ModStorageError::InvalidKey(key.to_string()));
        }
        Ok(self.values.remove(key).is_some())
    }

    pub fn set(&mut self, key: &str, value: toml::Value) -> Result<(), ModStorageError> {
        if key.is_empty() || key.len() > MAX_SETTING_KEY_LEN {
            return Err(ModStorageError::InvalidKey(key.to_string()));
        }
        if let toml::Value::String(ref s) = value {
            if s.len() > MAX_SETTING_STR_LEN {
                return Err(ModStorageError::InvalidKey(format!(
                    "string value for `{key}` exceeds {MAX_SETTING_STR_LEN} bytes"
                )));
            }
        }
        if !self.values.contains_key(key) && self.values.len() >= MAX_SETTINGS_KEYS {
            return Err(ModStorageError::CapacityExceeded);
        }
        self.values.insert(key.to_string(), value);
        Ok(())
    }

    /// Atomically persist all settings into `<slug>/settings.toml` (no-op in pure in-memory mode).
    pub fn save_atomic(&self) -> Result<(), ModStorageError> {
        let Some(path) = &self.settings_path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let encoded = toml::to_string_pretty(&self.values)
            .map_err(|e| ModStorageError::Toml(e.to_string()))?;
        write_file_atomic(path, encoded.as_bytes())?;
        Ok(())
    }

    /// Safely read a UTF-8 file inside the plugin's sandboxed `files/` directory (`None` if absent).
    pub fn read_mod_file(&self, rel_path: &str) -> Result<Option<String>, ModStorageError> {
        let rel = validate_mod_rel_path(rel_path)?;
        let Some(files_root) = &self.files_root else {
            return Ok(self
                .mem_files
                .get(&rel.to_string_lossy().replace('\\', "/"))
                .cloned());
        };
        let target = files_root.join(&rel);
        if !target.is_file() {
            return Ok(None);
        }
        let file = fs::File::open(&target)?;
        if file.metadata()?.len() > MAX_MOD_FILE_BYTES as u64 {
            return Err(ModStorageError::FileTooLarge);
        }
        let mut buf = Vec::new();
        file.take((MAX_MOD_FILE_BYTES as u64) + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > MAX_MOD_FILE_BYTES {
            return Err(ModStorageError::FileTooLarge);
        }
        let txt = String::from_utf8(buf)
            .map_err(|e| ModStorageError::InvalidPath(rel_path.to_string(), if e.utf8_error().valid_up_to() == 0 { "file is not UTF-8" } else { "file contains invalid UTF-8" }))?;
        Ok(Some(txt))
    }

    /// Safely write UTF-8 `content` atomically inside the plugin's sandboxed `files/` directory.
    pub fn write_mod_file(&mut self, rel_path: &str, content: &str) -> Result<(), ModStorageError> {
        if content.len() > MAX_MOD_FILE_BYTES {
            return Err(ModStorageError::FileTooLarge);
        }
        let rel = validate_mod_rel_path(rel_path)?;
        let Some(files_root) = &self.files_root else {
            self.mem_files
                .insert(rel.to_string_lossy().replace('\\', "/"), content.to_string());
            return Ok(());
        };
        let target = files_root.join(&rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        write_file_atomic(&target, content.as_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_toml_roundtrip_and_sandboxed_file_io() {
        let dir = std::env::temp_dir().join(format!("backlot_mod_storage_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let mut store = ModSettingsStore::open_for_plugin(&dir, "Acme.CoolMod").unwrap();
        store
            .set("gain", toml::Value::Float(1.25))
            .expect("set float");
        store
            .set("enabled", toml::Value::Boolean(true))
            .expect("set bool");
        store
            .set("greeting", toml::Value::String("Hey!".into()))
            .expect("set str");
        store.save_atomic().expect("save atomic settings.toml");

        let reloaded = ModSettingsStore::open_for_plugin(&dir, "Acme.CoolMod").unwrap();
        assert_eq!(reloaded.get("enabled"), Some(&toml::Value::Boolean(true)));
        assert_eq!(reloaded.get("gain"), Some(&toml::Value::Float(1.25)));
        assert_eq!(
            reloaded.get("greeting"),
            Some(&toml::Value::String("Hey!".into()))
        );

        let mut wstore = reloaded;
        wstore
            .write_mod_file("profiles/vip.json", "{\"trust\":0.9}")
            .expect("write nested mod file");
        assert_eq!(
            wstore.read_mod_file("profiles/vip.json").unwrap().as_deref(),
            Some("{\"trust\":0.9}")
        );

        for bad in ["../escape.txt", "/etc/passwd", r"C:\evil.txt", "a//b", ""] {
            assert!(wstore.write_mod_file(bad, "x").is_err(), "accepted {bad}");
            assert!(wstore.read_mod_file(bad).is_err(), "accepted {bad}");
        }

        let big = "a".repeat(MAX_MOD_FILE_BYTES + 1);
        assert!(matches!(
            wstore.write_mod_file("huge.txt", &big),
            Err(ModStorageError::FileTooLarge)
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
