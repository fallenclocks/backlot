use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

/// Canonical split storage paths separating portable game-root assets/packs/plugins
/// from persistent per-user data/saves/logs/cache (never under `Documents`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacklotPaths {
    pub game_root: PathBuf,
    pub backlot_root: PathBuf,
    pub packs_dir: PathBuf,
    pub plugins_dir: PathBuf,
    pub assets_dir: PathBuf,
    pub data_root: PathBuf,
    pub user_dir: PathBuf,
    pub saves_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl BacklotPaths {
    /// Resolve canonical portable and persistent directories.
    ///
    /// Persistent `data_root` resolution order:
    /// 1. Explicit `data_root_override` (if `Some` and non-empty)
    /// 2. `LOCALAPPDATA/Backlot` (when `LOCALAPPDATA` env var is set and non-empty)
    /// 3. `HOME/.local/share/Backlot` (when `HOME` env var is set and non-empty)
    /// 4. Fallback `<game_root>/Backlot/data`
    ///
    /// `Documents\` is never used.
    pub fn resolve(game_root: impl Into<PathBuf>, data_root_override: Option<PathBuf>) -> Self {
        Self::resolve_with_env(
            game_root.into(),
            data_root_override,
            std::env::var_os("LOCALAPPDATA"),
            std::env::var_os("HOME"),
        )
    }

    fn resolve_with_env(
        game_root: PathBuf,
        data_root_override: Option<PathBuf>,
        local_app_data: Option<OsString>,
        home: Option<OsString>,
    ) -> Self {
        let backlot_root = game_root.join("Backlot");
        let packs_dir = backlot_root.join("packs");
        let plugins_dir = backlot_root.join("plugins");
        let assets_dir = backlot_root.join("assets");

        let data_root = match data_root_override {
            Some(override_path) if !override_path.as_os_str().is_empty() => override_path,
            _ => match local_app_data.filter(|v| !v.is_empty()) {
                Some(lad) => PathBuf::from(lad).join("Backlot"),
                None => match home.filter(|v| !v.is_empty()) {
                    Some(h) => PathBuf::from(h).join(".local").join("share").join("Backlot"),
                    None => backlot_root.join("data"),
                },
            },
        };

        let user_dir = data_root.join("user");
        let saves_dir = data_root.join("saves");
        let logs_dir = data_root.join("logs");
        let cache_dir = data_root.join("cache");

        Self {
            game_root,
            backlot_root,
            packs_dir,
            plugins_dir,
            assets_dir,
            data_root,
            user_dir,
            saves_dir,
            logs_dir,
            cache_dir,
        }
    }

    /// Path to the user's non-destructive overrides file (`<user_dir>/overrides.toml`).
    pub fn user_overrides_path(&self) -> PathBuf {
        self.user_dir.join("overrides.toml")
    }

    /// Create all resolved portable and persistent directories if they do not exist.
    pub fn ensure_dirs(&self) -> io::Result<()> {
        for dir in [
            &self.backlot_root,
            &self.packs_dir,
            &self.plugins_dir,
            &self.assets_dir,
            &self.data_root,
            &self.user_dir,
            &self.saves_dir,
            &self.logs_dir,
            &self.cache_dir,
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }

    /// All resolved directory paths in deterministic order.
    pub fn all_dirs(&self) -> [&Path; 9] {
        [
            &self.backlot_root,
            &self.packs_dir,
            &self.plugins_dir,
            &self.assets_dir,
            &self.data_root,
            &self.user_dir,
            &self.saves_dir,
            &self.logs_dir,
            &self.cache_dir,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_no_documents_component(paths: &BacklotPaths) {
        for dir in paths.all_dirs() {
            for comp in dir.components() {
                let s = comp.as_os_str().to_string_lossy();
                assert!(
                    !s.eq_ignore_ascii_case("Documents"),
                    "path `{}` must never contain `Documents`",
                    dir.display()
                );
            }
        }
        let overrides = paths.user_overrides_path();
        for comp in overrides.components() {
            let s = comp.as_os_str().to_string_lossy();
            assert!(
                !s.eq_ignore_ascii_case("Documents"),
                "overrides path `{}` must never contain `Documents`",
                overrides.display()
            );
        }
    }

    #[test]
    fn resolve_splits_portable_and_persistent_with_override() {
        let game_root = PathBuf::from("/games/GTAV");
        let data_override = PathBuf::from("/var/data/Backlot");
        let paths = BacklotPaths::resolve(&game_root, Some(data_override.clone()));

        assert_eq!(paths.game_root, game_root);
        assert_eq!(paths.backlot_root, PathBuf::from("/games/GTAV/Backlot"));
        assert_eq!(paths.packs_dir, PathBuf::from("/games/GTAV/Backlot/packs"));
        assert_eq!(paths.plugins_dir, PathBuf::from("/games/GTAV/Backlot/plugins"));
        assert_eq!(paths.assets_dir, PathBuf::from("/games/GTAV/Backlot/assets"));

        assert_eq!(paths.data_root, data_override);
        assert_eq!(paths.user_dir, PathBuf::from("/var/data/Backlot/user"));
        assert_eq!(paths.saves_dir, PathBuf::from("/var/data/Backlot/saves"));
        assert_eq!(paths.logs_dir, PathBuf::from("/var/data/Backlot/logs"));
        assert_eq!(paths.cache_dir, PathBuf::from("/var/data/Backlot/cache"));
        assert_eq!(
            paths.user_overrides_path(),
            PathBuf::from("/var/data/Backlot/user/overrides.toml")
        );
        assert_no_documents_component(&paths);
    }

    #[test]
    fn resolve_uses_localappdata_then_home_then_portable_fallback() {
        let game_root = PathBuf::from("/games/GTAV");

        let from_lad = BacklotPaths::resolve_with_env(
            game_root.clone(),
            None,
            Some(OsString::from("/Users/alice/AppData/Local")),
            Some(OsString::from("/Users/alice")),
        );
        assert_eq!(
            from_lad.data_root,
            PathBuf::from("/Users/alice/AppData/Local/Backlot")
        );
        assert_no_documents_component(&from_lad);

        let from_home = BacklotPaths::resolve_with_env(
            game_root.clone(),
            None,
            None,
            Some(OsString::from("/home/alice")),
        );
        assert_eq!(
            from_home.data_root,
            PathBuf::from("/home/alice/.local/share/Backlot")
        );
        assert_no_documents_component(&from_home);

        let from_fallback = BacklotPaths::resolve_with_env(game_root, None, None, None);
        assert_eq!(
            from_fallback.data_root,
            PathBuf::from("/games/GTAV/Backlot/data")
        );
        assert_no_documents_component(&from_fallback);
    }

    #[test]
    fn ensure_dirs_creates_all_split_directories() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_paths_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let game_root = tmp.join("game");
        let data_root = tmp.join("persistent");
        let paths = BacklotPaths::resolve(&game_root, Some(data_root));

        paths.ensure_dirs().expect("ensure_dirs should succeed");
        for dir in paths.all_dirs() {
            assert!(dir.is_dir(), "expected directory `{}` to exist", dir.display());
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}
