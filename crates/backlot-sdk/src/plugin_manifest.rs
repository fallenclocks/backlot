use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Component, Path},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Maximum permitted byte size of a `plugin.toml` file (256 KiB).
pub const MAX_PLUGIN_MANIFEST_BYTES: u64 = 256 * 1024;

/// Opt-in `plugin.toml` capability that enables per-frame `on_frame(ev)` Lua callbacks.
pub const CAPABILITY_ON_FRAME: &str = "on_frame";

#[derive(Debug, Error)]
pub enum PluginManifestError {
    #[error("failed to read plugin.toml: {0}")]
    Io(#[from] io::Error),
    #[error("failed to parse plugin.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("plugin.toml exceeds maximum size of {max} bytes (got {size} bytes)")]
    TooLarge { size: u64, max: u64 },
    #[error("invalid plugin.toml field `{field}`: {reason}")]
    InvalidField { field: &'static str, reason: String },
}

fn default_version() -> String {
    "0.1.0".to_string()
}

fn default_enabled() -> bool {
    true
}

/// Optional per-plugin manifest stored alongside a plugin entrypoint (`plugin.toml`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    pub entry: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub default_config: BTreeMap<String, String>,
}

impl PluginManifest {
    pub fn has_capability(&self, cap: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(cap))
    }
}

pub fn validate_plugin_manifest(manifest: &PluginManifest) -> Result<(), PluginManifestError> {
    if manifest.id.trim().is_empty() {
        return Err(PluginManifestError::InvalidField {
            field: "id",
            reason: "must be non-empty".into(),
        });
    }
    if manifest.name.trim().is_empty() {
        return Err(PluginManifestError::InvalidField {
            field: "name",
            reason: "must be non-empty".into(),
        });
    }
    if manifest.entry.trim().is_empty() {
        return Err(PluginManifestError::InvalidField {
            field: "entry",
            reason: "must be non-empty".into(),
        });
    }
    let entry_path = Path::new(&manifest.entry);
    if entry_path.is_absolute() {
        return Err(PluginManifestError::InvalidField {
            field: "entry",
            reason: "must be a relative path".into(),
        });
    }
    for comp in entry_path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(PluginManifestError::InvalidField {
                field: "entry",
                reason: "path traversal is disallowed".into(),
            });
        }
    }
    if let Some(ref kind) = manifest.kind {
        let lower = kind.to_ascii_lowercase();
        if lower != "lua" && lower != "lua54" && lower != "native" && lower != "cabi" {
            return Err(PluginManifestError::InvalidField {
                field: "kind",
                reason: format!("unsupported kind `{kind}` (expected `lua` or `native`)"),
            });
        }
    }
    for cap in &manifest.capabilities {
        if cap.trim().is_empty() || cap.chars().any(char::is_whitespace) {
            return Err(PluginManifestError::InvalidField {
                field: "capabilities",
                reason: format!("invalid capability `{cap}` (must be non-empty without whitespace)"),
            });
        }
    }
    Ok(())
}

pub fn parse_plugin_manifest_toml(content: &str) -> Result<PluginManifest, PluginManifestError> {
    let manifest: PluginManifest = toml::from_str(content)?;
    validate_plugin_manifest(&manifest)?;
    Ok(manifest)
}

pub fn load_plugin_manifest_bounded(path: &Path) -> Result<PluginManifest, PluginManifestError> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_PLUGIN_MANIFEST_BYTES {
        return Err(PluginManifestError::TooLarge {
            size: meta.len(),
            max: MAX_PLUGIN_MANIFEST_BYTES,
        });
    }
    let mut buf = Vec::new();
    file.take(MAX_PLUGIN_MANIFEST_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_PLUGIN_MANIFEST_BYTES {
        return Err(PluginManifestError::TooLarge {
            size: buf.len() as u64,
            max: MAX_PLUGIN_MANIFEST_BYTES,
        });
    }
    let content =
        String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    parse_plugin_manifest_toml(&content)
}

pub type SortedManifestedPlugins<T> = (Vec<(PluginManifest, T)>, Vec<(String, String)>);

/// Topologically sort manifested plugins by `dependencies` while isolating missing
/// dependencies or cycles into `rejected` `(id, reason)` entries.
pub fn sort_manifested_plugins<T>(
    entries: Vec<(PluginManifest, T)>,
) -> SortedManifestedPlugins<T> {
    let mut by_id: BTreeMap<String, (PluginManifest, T)> = BTreeMap::new();
    let mut rejected: Vec<(String, String)> = Vec::new();

    for (manifest, payload) in entries {
        if !manifest.enabled {
            continue;
        }
        let id = manifest.id.clone();
        if by_id.contains_key(&id) {
            rejected.push((id.clone(), format!("duplicate plugin id `{id}`")));
            continue;
        }
        by_id.insert(id, (manifest, payload));
    }

    // Iteratively quarantine plugins with missing dependencies.
    loop {
        let mut missing_ids = Vec::new();
        for (id, (manifest, _)) in &by_id {
            for dep in &manifest.dependencies {
                if !by_id.contains_key(dep) {
                    missing_ids.push((
                        id.clone(),
                        format!("plugin `{id}` requires missing or disabled dependency `{dep}`"),
                    ));
                    break;
                }
            }
        }
        if missing_ids.is_empty() {
            break;
        }
        for (id, reason) in missing_ids {
            by_id.remove(&id);
            rejected.push((id, reason));
        }
    }

    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in by_id.keys() {
        in_degree.insert(id.clone(), 0);
    }
    for (id, (manifest, _)) in &by_id {
        let unique_deps: BTreeSet<&String> = manifest.dependencies.iter().collect();
        for dep in unique_deps {
            dependents.entry(dep.clone()).or_default().push(id.clone());
            if let Some(deg) = in_degree.get_mut(id) {
                *deg += 1;
            }
        }
    }

    let mut ready: BTreeSet<String> = in_degree
        .iter()
        .filter_map(|(id, &deg)| if deg == 0 { Some(id.clone()) } else { None })
        .collect();
    let mut ordered_ids = Vec::with_capacity(by_id.len());

    while let Some(id) = ready.pop_first() {
        ordered_ids.push(id.clone());
        if let Some(children) = dependents.get(&id) {
            for child in children {
                if let Some(deg) = in_degree.get_mut(child) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(child.clone());
                    }
                }
            }
        }
    }

    if ordered_ids.len() != by_id.len() {
        let cycle_ids: Vec<String> = in_degree
            .into_iter()
            .filter_map(|(id, deg)| if deg > 0 { Some(id) } else { None })
            .collect();
        let desc = cycle_ids.join(", ");
        for id in cycle_ids {
            by_id.remove(&id);
            rejected.push((id, format!("dependency cycle among plugins: {desc}")));
        }
    }

    let mut ordered = Vec::with_capacity(ordered_ids.len());
    for id in ordered_ids {
        if let Some(entry) = by_id.remove(&id) {
            ordered.push(entry);
        }
    }
    (ordered, rejected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_manifest_parses_optional_author_description_and_homepage() {
        let with_meta = parse_plugin_manifest_toml(
            r#"
id = "community.test"
name = "Community Test"
version = "2.1.0"
author = "Alex"
description = "Adds test interactions."
homepage = "https://www.nexusmods.com/example"
entry = "main.lua"
"#,
        )
        .unwrap();
        assert_eq!(with_meta.author.as_deref(), Some("Alex"));
        assert_eq!(
            with_meta.description.as_deref(),
            Some("Adds test interactions.")
        );
        assert_eq!(
            with_meta.homepage.as_deref(),
            Some("https://www.nexusmods.com/example")
        );

        let minimal = parse_plugin_manifest_toml(
            r#"
id = "community.min"
name = "Minimal"
entry = "main.lua"
"#,
        )
        .unwrap();
        assert_eq!(minimal.author, None);
        assert_eq!(minimal.description, None);
        assert_eq!(minimal.homepage, None);
    }
}
