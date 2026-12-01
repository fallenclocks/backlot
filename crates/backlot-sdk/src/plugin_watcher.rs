//! Lightweight stdlib polling watcher for `.lua` scripts, `plugin.toml`, and `menu.toml`
//! inside a Backlot plugins directory (depth <= 2) for safe runtime hot-reload.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

fn fnv1a_update(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h
}

fn is_watched_plugin_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.eq_ignore_ascii_case("plugin.toml") || name.eq_ignore_ascii_case("menu.toml") {
        return true;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
}

fn collect_plugin_dir_entries(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut BTreeMap<String, (u64, u128)>,
) {
    if depth > 2 {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            if depth < 2 {
                collect_plugin_dir_entries(root, &path, depth + 1, out);
            }
        } else if ft.is_file() && is_watched_plugin_file(&path) {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            out.insert(rel, (meta.len(), mtime_ns));
        }
    }
}

fn fingerprint_plugin_dir(root: &Path) -> u64 {
    let mut entries = BTreeMap::new();
    if root.is_dir() {
        collect_plugin_dir_entries(root, root, 0, &mut entries);
    }
    let mut h = FNV_OFFSET_BASIS;
    h = fnv1a_update(h, &(entries.len() as u64).to_le_bytes());
    for (rel, (len, mtime_ns)) in entries {
        h = fnv1a_update(h, rel.as_bytes());
        h = fnv1a_update(h, &len.to_le_bytes());
        h = fnv1a_update(h, &mtime_ns.to_le_bytes());
    }
    h
}

/// Polling watcher for `.lua`, `plugin.toml`, and `menu.toml` changes inside `/plugins`.
#[derive(Debug)]
pub struct PluginDirWatcher {
    root: PathBuf,
    last_fingerprint: u64,
    has_polled: bool,
}

impl PluginDirWatcher {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            last_fingerprint: 0,
            has_polled: false,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Capture initial directory state without firing a spurious reload on the first poll.
    pub fn prime(&mut self) {
        self.last_fingerprint = fingerprint_plugin_dir(&self.root);
        self.has_polled = true;
    }

    /// Return `Some(new_fingerprint)` if watched plugin scripts or manifests changed since the last check.
    pub fn poll_changed(&mut self) -> Option<u64> {
        let fp = fingerprint_plugin_dir(&self.root);
        if self.has_polled && fp == self.last_fingerprint {
            return None;
        }
        self.has_polled = true;
        self.last_fingerprint = fp;
        Some(fp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prime_suppresses_initial_reload_and_detects_lua_modification() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_plugin_watcher_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("my_mod")).unwrap();
        let lua_path = dir.join("my_mod/plugin.lua");
        fs::write(&lua_path, "-- v1\nfunction on_init() end\n").unwrap();

        let mut watcher = PluginDirWatcher::new(dir.clone());
        watcher.prime();
        assert_eq!(watcher.poll_changed(), None);

        fs::write(&lua_path, "-- v2 changed size and contents\nfunction on_init() end\n")
            .unwrap();
        assert!(watcher.poll_changed().is_some());
        assert_eq!(watcher.poll_changed(), None);

        let _ = fs::remove_dir_all(&dir);
    }
}
