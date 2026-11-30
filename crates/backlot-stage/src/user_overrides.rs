use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::Path,
};

use backlot_bridge::write_file_atomic_with_backup;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::manifest::PackManifest;

/// Maximum permitted byte size of `user/overrides.toml` (1 MiB).
pub const MAX_USER_OVERRIDES_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Error)]
pub enum UserOverridesError {
    #[error("failed to read/write user overrides: {0}")]
    Io(#[from] io::Error),
    #[error("failed to parse user overrides TOML: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("failed to serialize user overrides TOML: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("unsupported user overrides schema_version {0} (expected 1)")]
    UnsupportedSchemaVersion(u32),
    #[error("user overrides file exceeds maximum size of {max} bytes (got {size} bytes)")]
    TooLarge { size: u64, max: u64 },
}

fn default_schema_version() -> u32 {
    1
}

/// Non-destructive per-user overrides stored in `<data_root>/user/overrides.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UserOverrides {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub disabled_packs: BTreeSet<String>,
    /// Plugin IDs disabled by the user in the F9 Mod Manager (`overrides.toml`).
    pub disabled_plugins: BTreeSet<String>,
    /// Scene IDs formatted as `"pack_id:scene_id"` or bare `"scene_id"`.
    pub disabled_scenes: BTreeSet<String>,
    /// Priority adjustments keyed by `"pack_id:override_id"` or bare `"override_id"`.
    pub override_priority_deltas: BTreeMap<String, i32>,
    /// Per-plugin configuration key-value tables.
    pub plugin_config: BTreeMap<String, BTreeMap<String, String>>,
}

impl Default for UserOverrides {
    fn default() -> Self {
        Self {
            schema_version: 1,
            disabled_packs: BTreeSet::new(),
            disabled_plugins: BTreeSet::new(),
            disabled_scenes: BTreeSet::new(),
            override_priority_deltas: BTreeMap::new(),
            plugin_config: BTreeMap::new(),
        }
    }
}

/// Load `user/overrides.toml` with bounded reading. Returns `UserOverrides::default()`
/// if the file does not exist.
pub fn load_user_overrides(path: &Path) -> Result<UserOverrides, UserOverridesError> {
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Ok(UserOverrides::default());
        }
        Err(err) => return Err(UserOverridesError::Io(err)),
    };

    let meta = file.metadata()?;
    if meta.len() > MAX_USER_OVERRIDES_BYTES {
        return Err(UserOverridesError::TooLarge {
            size: meta.len(),
            max: MAX_USER_OVERRIDES_BYTES,
        });
    }

    let mut buf = Vec::new();
    file.take(MAX_USER_OVERRIDES_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_USER_OVERRIDES_BYTES {
        return Err(UserOverridesError::TooLarge {
            size: buf.len() as u64,
            max: MAX_USER_OVERRIDES_BYTES,
        });
    }

    let content =
        String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let parsed: UserOverrides = toml::from_str(&content)?;
    if parsed.schema_version != 1 {
        return Err(UserOverridesError::UnsupportedSchemaVersion(
            parsed.schema_version,
        ));
    }
    Ok(parsed)
}

/// Atomically persist `UserOverrides` to `path`, rotating any previous file into `<name>.bak`.
pub fn save_user_overrides_atomic(
    path: &Path,
    overrides: &UserOverrides,
) -> Result<(), UserOverridesError> {
    if overrides.schema_version != 1 {
        return Err(UserOverridesError::UnsupportedSchemaVersion(
            overrides.schema_version,
        ));
    }
    let serialized = toml::to_string_pretty(overrides)?;
    write_file_atomic_with_backup(path, serialized.as_bytes())?;
    Ok(())
}

/// Apply non-destructive user overrides to a set of loaded `PackManifest`s:
/// - Filters out `disabled_packs`
/// - Filters out `disabled_scenes` (`"pack_id:scene_id"` or `"scene_id"`)
/// - Adjusts `PartialOverrideSpec.priority` saturating within `u8` `[0..=255]`
pub fn apply_user_overrides(
    packs: Vec<PackManifest>,
    overrides: &UserOverrides,
) -> Vec<PackManifest> {
    packs
        .into_iter()
        .filter(|pack| !overrides.disabled_packs.contains(&pack.pack.id))
        .map(|mut pack| {
            let pack_id = pack.pack.id.clone();
            pack.scenes.retain(|scene| {
                let qualified = format!("{pack_id}:{}", scene.id);
                !overrides.disabled_scenes.contains(&qualified)
                    && !overrides.disabled_scenes.contains(&scene.id)
            });

            for ov in &mut pack.overrides {
                let qualified = format!("{pack_id}:{}", ov.id);
                let delta = overrides
                    .override_priority_deltas
                    .get(&qualified)
                    .or_else(|| overrides.override_priority_deltas.get(&ov.id))
                    .copied()
                    .unwrap_or(0);
                if delta != 0 {
                    ov.priority = (ov.priority as i64 + delta as i64).clamp(0, 255) as u8;
                }
            }
            pack
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use backlot_bridge::backup_path_for;

    use super::*;
    use crate::manifest::parse_manifest_toml;

    #[test]
    fn load_missing_returns_default_and_roundtrips_with_atomic_backup() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_user_overrides_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();
        let path = tmp.join("user").join("overrides.toml");

        // Missing file -> Default.
        let initial = load_user_overrides(&path).unwrap();
        assert_eq!(initial, UserOverrides::default());

        // First atomic save.
        let mut first = UserOverrides::default();
        first.disabled_packs.insert("acme.old-pack".into());
        first.disabled_scenes.insert("acme.core:intro".into());
        first.override_priority_deltas.insert("heavy_hit".into(), 20);
        first
            .plugin_config
            .entry("camera.director".into())
            .or_default()
            .insert("fov_bias".into(), "4.5".into());

        save_user_overrides_atomic(&path, &first).unwrap();
        let loaded_first = load_user_overrides(&path).unwrap();
        assert_eq!(loaded_first, first);
        assert!(!backup_path_for(&path).exists());

        // Second atomic save -> creates .bak containing first save.
        let mut second = first.clone();
        second.disabled_packs.insert("acme.extra".into());
        save_user_overrides_atomic(&path, &second).unwrap();

        let loaded_second = load_user_overrides(&path).unwrap();
        assert_eq!(loaded_second, second);

        let bak_path = backup_path_for(&path);
        assert!(bak_path.exists(), "expected .bak file after overwrite");
        let bak_parsed = load_user_overrides(&bak_path).unwrap();
        assert_eq!(bak_parsed, first);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn apply_user_overrides_filters_packs_scenes_and_saturates_priority() {
        let pack_a = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.alpha"
name = "Alpha"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "keep_me"
display_name = "Keep"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
[[scenes]]
id = "hide_qualified"
display_name = "Hide Qualified"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
[[scenes]]
id = "hide_bare"
display_name = "Hide Bare"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
[[overrides]]
id = "boost_high"
target_scene = "acme.alpha:keep_me"
target_node = "n1"
priority = 240
camera_hint = "wide"
[[overrides]]
id = "drop_low"
target_scene = "acme.alpha:keep_me"
target_node = "n1"
priority = 10
camera_hint = "close"
"#,
        )
        .unwrap();

        let pack_b = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "acme.beta"
name = "Beta"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "beta_scene"
display_name = "Beta"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let mut overrides = UserOverrides::default();
        overrides.disabled_packs.insert("acme.beta".into());
        overrides
            .disabled_scenes
            .insert("acme.alpha:hide_qualified".into());
        overrides.disabled_scenes.insert("hide_bare".into());
        overrides
            .override_priority_deltas
            .insert("acme.alpha:boost_high".into(), 50);
        overrides
            .override_priority_deltas
            .insert("drop_low".into(), -50);

        let result = apply_user_overrides(vec![pack_a, pack_b], &overrides);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].pack.id, "acme.alpha");
        assert_eq!(result[0].scenes.len(), 1);
        assert_eq!(result[0].scenes[0].id, "keep_me");
        assert_eq!(result[0].overrides[0].priority, 255);
        assert_eq!(result[0].overrides[1].priority, 0);
    }
}
