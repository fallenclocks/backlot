use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use backlot_bridge::write_file_atomic;
use backlot_menu::{
    HotkeyConflict, HotkeyRegistration, HotkeyRegistry, KeyChord, KeyModifiers, MenuHost,
    MenuItem, MenuSettingsSnapshot, MenuTab, MenuValue,
};
use backlot_plugin_abi::hash_canonical_str;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_MENU_MANIFEST_BYTES: u64 = 256 * 1024;

#[derive(Debug, Error)]
pub enum MenuManifestError {
    #[error("failed to read menu.toml: {0}")]
    Io(#[from] io::Error),
    #[error("failed to parse menu.toml: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("menu.toml exceeds maximum size of {max} bytes (got {size} bytes)")]
    TooLarge { size: u64, max: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuTabManifest {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub priority: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuItemManifest {
    pub id: String,
    #[serde(default)]
    pub tab_id: Option<String>,
    pub label: String,
    pub kind: String,
    #[serde(default)]
    pub default_bool: bool,
    #[serde(default)]
    pub default_f32: f32,
    #[serde(default)]
    pub min: f32,
    #[serde(default = "default_one")]
    pub max: f32,
    #[serde(default = "default_step")]
    pub step: f32,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub repeat: Option<String>,
    #[serde(default)]
    pub repeat_labels: Vec<String>,
}

fn default_one() -> f32 {
    1.0
}

fn default_step() -> f32 {
    0.1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotkeyManifest {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub vk: u32,
    #[serde(default)]
    pub chord: Option<String>,
    #[serde(default)]
    pub modifiers: Vec<String>,
    #[serde(default)]
    pub allow_conflict: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuManifest {
    #[serde(default)]
    pub tab: Option<MenuTabManifest>,
    #[serde(default)]
    pub items: Vec<MenuItemManifest>,
    #[serde(default)]
    pub hotkeys: Vec<HotkeyManifest>,
}

pub fn load_menu_manifest_bounded(path: &Path) -> Result<MenuManifest, MenuManifestError> {
    let meta = fs::metadata(path)?;
    if meta.len() > MAX_MENU_MANIFEST_BYTES {
        return Err(MenuManifestError::TooLarge {
            size: meta.len(),
            max: MAX_MENU_MANIFEST_BYTES,
        });
    }
    let mut file = File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len() as usize);
    (&mut file)
        .take(MAX_MENU_MANIFEST_BYTES + 1)
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > MAX_MENU_MANIFEST_BYTES {
        return Err(MenuManifestError::TooLarge {
            size: buf.len() as u64,
            max: MAX_MENU_MANIFEST_BYTES,
        });
    }
    let text = String::from_utf8_lossy(&buf);
    Ok(toml::from_str(&text)?)
}

pub fn apply_menu_manifest(
    plugin_id: &str,
    plugin_id_hash: u64,
    manifest: &MenuManifest,
    menu: &mut MenuHost,
    hotkeys: &mut HotkeyRegistry,
) -> Vec<HotkeyConflict> {
    let default_tab_hash = if let Some(tab) = &manifest.tab {
        let th = hash_canonical_str(&tab.id);
        let _ = menu.register_tab(MenuTab {
            id_hash: th,
            owner_id: plugin_id_hash,
            title: tab.title.clone(),
            priority: tab.priority,
        });
        th
    } else {
        hash_canonical_str(plugin_id)
    };

    for item in &manifest.items {
        let tab_id_hash = item
            .tab_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(hash_canonical_str)
            .unwrap_or(default_tab_hash);
        let val = match item.kind.trim().to_ascii_lowercase().as_str() {
            "toggle" => MenuValue::Toggle(item.default_bool),
            "slider" => MenuValue::Slider {
                value: item.default_f32,
                min: item.min,
                max: item.max,
                step: item.step,
            }
            .sanitized(),
            "choice" => MenuValue::Choice {
                selected: 0,
                options: item.options.clone(),
            }
            .sanitized(),
            "read_only" | "readonly" => MenuValue::ReadOnly(item.text.clone()),
            _ => MenuValue::Action,
        };
        if item.repeat.as_deref() == Some("role") {
            let labels: Vec<String> = if item.repeat_labels.is_empty() {
                vec!["Role 1".to_string(), "Role 2".to_string()]
            } else {
                item.repeat_labels.clone()
            };
            for (idx, role_label) in labels.iter().enumerate() {
                let rep_id = format!("{}:{}", item.id, idx);
                let _ = menu.register_item(MenuItem {
                    id_hash: hash_canonical_str(&rep_id),
                    tab_id_hash,
                    owner_id: plugin_id_hash,
                    label: format!("{} ({})", item.label, role_label),
                    value: val.clone(),
                    priority: item.priority,
                });
            }
        } else {
            let _ = menu.register_item(MenuItem {
                id_hash: hash_canonical_str(&item.id),
                tab_id_hash,
                owner_id: plugin_id_hash,
                label: item.label.clone(),
                value: val,
                priority: item.priority,
            });
        }
    }

    let mut conflicts = Vec::new();
    for hk in &manifest.hotkeys {
        let chord = if let Some(ref chord_str) = hk.chord {
            KeyChord::parse(chord_str)
                .unwrap_or_else(|| KeyChord::new(hk.vk, KeyModifiers::from_names(&hk.modifiers).bits()))
        } else {
            KeyChord::new(hk.vk, KeyModifiers::from_names(&hk.modifiers).bits())
        };
        if let Ok(Some(c)) = hotkeys.register(HotkeyRegistration {
            action_id_hash: hash_canonical_str(&hk.id),
            owner_id: plugin_id_hash,
            owner_name: plugin_id.to_string(),
            label: hk.label.clone(),
            default_chord: chord,
            active_chord: chord,
            allow_conflict: hk.allow_conflict,
        }) {
            conflicts.push(c);
        }
    }
    conflicts
}

pub fn save_menu_settings_atomic(
    path: &Path,
    menu: &MenuHost,
    hotkeys: &HotkeyRegistry,
) -> io::Result<()> {
    let snap = MenuSettingsSnapshot {
        version: 1,
        item_values: menu.export_item_values(),
        hotkey_overrides: hotkeys.export_user_overrides(),
    };
    let json = serde_json::to_vec_pretty(&snap).map_err(io::Error::other)?;
    write_file_atomic(path, &json)
}

pub fn load_menu_settings(path: &Path) -> io::Result<MenuSettingsSnapshot> {
    let bytes = fs::read(path)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}
