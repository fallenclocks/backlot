use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{
    linter::{lint_manifest, LintSeverity},
    manifest::{parse_manifest_toml, PackManifest},
};

/// Diagnostic emitted while discovering, validating, or dependency-sorting pack manifests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackLoadIssue {
    pub code: &'static str,
    pub pack_id: Option<String>,
    pub path: Option<String>,
    pub message: String,
    pub hint: Option<String>,
}

/// Dependency-ordered pack manifests loaded from disk alongside metadata.
#[derive(Debug, Clone)]
pub struct LoadedPackSet {
    pub packs: Vec<PackManifest>,
    pub manifest_paths: Vec<PathBuf>,
    pub latest_mtime_ms: u64,
}

/// Validate unique pack IDs, SemVer dependencies/conflicts, and topologically sort packs
/// deterministically so dependencies always precede dependents.
pub fn resolve_pack_load_order(
    packs: Vec<PackManifest>,
) -> Result<Vec<PackManifest>, Vec<PackLoadIssue>> {
    let mut issues = Vec::new();
    let mut by_id: BTreeMap<String, PackManifest> = BTreeMap::new();
    let mut versions: BTreeMap<String, Version> = BTreeMap::new();

    for pack in packs {
        let id = pack.pack.id.clone();
        if by_id.contains_key(&id) {
            issues.push(PackLoadIssue {
                code: "E0223",
                pack_id: Some(id.clone()),
                path: None,
                message: format!("duplicate pack id `{id}` across pack set"),
                hint: Some("Give each pack in the directory a unique `pack.id`.".into()),
            });
            continue;
        }
        match Version::parse(&pack.pack.version) {
            Ok(ver) => {
                versions.insert(id.clone(), ver);
            }
            Err(err) => {
                issues.push(PackLoadIssue {
                    code: "E0221",
                    pack_id: Some(id.clone()),
                    path: None,
                    message: format!("invalid SemVer version `{}`: {err}", pack.pack.version),
                    hint: Some("Use strict SemVer 2.0.0 such as `1.0.0`.".into()),
                });
            }
        }
        by_id.insert(id, pack);
    }

    for (id, pack) in &by_id {
        for (dep_id, req_str) in &pack.dependencies {
            let req = match VersionReq::parse(req_str) {
                Ok(r) => r,
                Err(err) => {
                    issues.push(PackLoadIssue {
                        code: "E0221",
                        pack_id: Some(id.clone()),
                        path: None,
                        message: format!(
                            "pack `{id}` has invalid SemVer requirement `{req_str}` for `{dep_id}`: {err}"
                        ),
                        hint: Some("Use a valid SemVer range such as `^1.0.0`.".into()),
                    });
                    continue;
                }
            };
            match versions.get(dep_id) {
                Some(dep_ver) if req.matches(dep_ver) => {}
                Some(dep_ver) => {
                    issues.push(PackLoadIssue {
                        code: "E0221",
                        pack_id: Some(id.clone()),
                        path: None,
                        message: format!(
                            "pack `{id}` requires `{dep_id}` {req_str}, found {dep_ver}"
                        ),
                        hint: Some(
                            "Update the dependency pack to a compatible SemVer version.".into(),
                        ),
                    });
                }
                None if !by_id.contains_key(dep_id) => {
                    issues.push(PackLoadIssue {
                        code: "E0220",
                        pack_id: Some(id.clone()),
                        path: None,
                        message: format!(
                            "pack `{id}` requires missing dependency `{dep_id}` ({req_str})"
                        ),
                        hint: Some("Install the missing dependency pack in the packs directory.".into()),
                    });
                }
                None => {}
            }
        }

        for (conf_id, req_str) in &pack.conflicts {
            let req = match VersionReq::parse(req_str) {
                Ok(r) => r,
                Err(err) => {
                    issues.push(PackLoadIssue {
                        code: "E0221",
                        pack_id: Some(id.clone()),
                        path: None,
                        message: format!(
                            "pack `{id}` has invalid conflict SemVer requirement `{req_str}` for `{conf_id}`: {err}"
                        ),
                        hint: Some("Use a valid SemVer range such as `>=0.1.0`.".into()),
                    });
                    continue;
                }
            };
            if let Some(conf_ver) = versions.get(conf_id) {
                if req.matches(conf_ver) {
                    issues.push(PackLoadIssue {
                        code: "E0222",
                        pack_id: Some(id.clone()),
                        path: None,
                        message: format!(
                            "pack `{id}` conflicts with installed `{conf_id}` {conf_ver} ({req_str})"
                        ),
                        hint: Some("Remove or disable one of the conflicting packs.".into()),
                    });
                }
            }
        }
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    // Kahn's topological sort with a lexicographically ordered ready set for determinism.
    let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
    let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in by_id.keys() {
        in_degree.insert(id.clone(), 0);
    }
    for (id, pack) in &by_id {
        for dep_id in pack.dependencies.keys() {
            dependents
                .entry(dep_id.clone())
                .or_default()
                .push(id.clone());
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
        let remaining: Vec<String> = in_degree
            .into_iter()
            .filter_map(|(id, deg)| if deg > 0 { Some(id) } else { None })
            .collect();
        issues.push(PackLoadIssue {
            code: "E0224",
            pack_id: remaining.first().cloned(),
            path: None,
            message: format!(
                "dependency cycle detected among packs: {}",
                remaining.join(", ")
            ),
            hint: Some("Break the circular `[dependencies]` edge between these packs.".into()),
        });
        return Err(issues);
    }

    let mut ordered = Vec::with_capacity(ordered_ids.len());
    for id in ordered_ids {
        if let Some(pack) = by_id.remove(&id) {
            ordered.push(pack);
        }
    }
    Ok(ordered)
}

/// Discover `manifest.toml` paths from a manifest file, single pack directory,
/// or multi-pack directory containing `<subdir>/manifest.toml` entries.
pub fn discover_manifest_paths(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    if dir.is_file() {
        return Ok(vec![dir.to_path_buf()]);
    }
    if dir.is_dir() {
        let direct = dir.join("manifest.toml");
        if direct.is_file() {
            return Ok(vec![direct]);
        }
    }

    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            let candidate = path.join("manifest.toml");
            if candidate.is_file() {
                paths.push(candidate);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn file_mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Load, parse, lint, and dependency-sort all packs discovered under `dir`.
pub fn load_packs_from_dir(dir: &Path) -> Result<LoadedPackSet, Vec<PackLoadIssue>> {
    let paths = match discover_manifest_paths(dir) {
        Ok(p) if p.is_empty() => {
            return Err(vec![PackLoadIssue {
                code: "E0225",
                pack_id: None,
                path: Some(dir.display().to_string()),
                message: "no `manifest.toml` files found in pack directory".into(),
                hint: Some(
                    "Place pack subdirectories containing `manifest.toml` inside the packs directory."
                        .into(),
                ),
            }]);
        }
        Ok(p) => p,
        Err(err) => {
            return Err(vec![PackLoadIssue {
                code: "E0225",
                pack_id: None,
                path: Some(dir.display().to_string()),
                message: format!("failed to scan pack directory: {err}"),
                hint: Some("Verify the directory exists and is readable.".into()),
            }]);
        }
    };

    let mut issues = Vec::new();
    let mut manifests = Vec::with_capacity(paths.len());
    let mut id_to_path: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut latest_mtime_ms = 0u64;

    for path in &paths {
        let path_str = path.display().to_string();
        if let Ok(meta) = fs::metadata(path) {
            latest_mtime_ms = latest_mtime_ms.max(file_mtime_ms(&meta));
        }

        let content = match fs::read_to_string(path) {
            Ok(c) => c,
            Err(err) => {
                issues.push(PackLoadIssue {
                    code: "E0225",
                    pack_id: None,
                    path: Some(path_str),
                    message: format!("failed to read manifest: {err}"),
                    hint: Some("Ensure `manifest.toml` is readable UTF-8.".into()),
                });
                continue;
            }
        };

        let manifest = match parse_manifest_toml(&content) {
            Ok(m) => m,
            Err(err) => {
                issues.push(PackLoadIssue {
                    code: "E0225",
                    pack_id: None,
                    path: Some(path_str),
                    message: err.to_string(),
                    hint: Some(
                        "Check TOML syntax and ensure all keys match `schemas/manifest.schema.json`."
                            .into(),
                    ),
                });
                continue;
            }
        };

        let mut has_error = false;
        for li in lint_manifest(&manifest) {
            if li.severity == LintSeverity::Error {
                has_error = true;
                issues.push(PackLoadIssue {
                    code: "E0225",
                    pack_id: Some(manifest.pack.id.clone()),
                    path: Some(path_str.clone()),
                    message: format!("[{}] {}: {}", li.code, li.field, li.message),
                    hint: li.hint,
                });
            }
        }
        if !has_error {
            id_to_path
                .entry(manifest.pack.id.clone())
                .or_insert_with(|| path.clone());
            manifests.push(manifest);
        }
    }

    if !issues.is_empty() {
        return Err(issues);
    }

    let sorted = resolve_pack_load_order(manifests).map_err(|mut resolve_issues| {
        for issue in &mut resolve_issues {
            if issue.path.is_none() {
                if let Some(pid) = &issue.pack_id {
                    issue.path = id_to_path.get(pid).map(|p| p.display().to_string());
                }
            }
        }
        resolve_issues
    })?;

    let manifest_paths = sorted
        .iter()
        .filter_map(|p| id_to_path.get(&p.pack.id).cloned())
        .collect();

    Ok(LoadedPackSet {
        packs: sorted,
        manifest_paths,
        latest_mtime_ms,
    })
}

/// Deterministic stdlib polling watcher for a pack file or `/packs` directory.
#[derive(Debug)]
pub struct PackDirWatcher {
    dir: PathBuf,
    last_fingerprints: BTreeMap<PathBuf, (u128, u64)>,
    has_polled: bool,
}

impl PackDirWatcher {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            last_fingerprints: BTreeMap::new(),
            has_polled: false,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn poll_reload(&mut self) -> Option<Result<LoadedPackSet, Vec<PackLoadIssue>>> {
        let current = collect_fingerprints(&self.dir);
        if self.has_polled && current == self.last_fingerprints {
            return None;
        }
        self.has_polled = true;
        self.last_fingerprints = current;
        Some(load_packs_from_dir(&self.dir))
    }
}

fn collect_fingerprints(dir: &Path) -> BTreeMap<PathBuf, (u128, u64)> {
    let mut map = BTreeMap::new();
    let Ok(paths) = discover_manifest_paths(dir) else {
        return map;
    };
    for path in paths {
        let fp = match fs::metadata(&path) {
            Ok(meta) => {
                let mtime_ns = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                (mtime_ns, meta.len())
            }
            Err(_) => (0, 0),
        };
        map.insert(path, fp);
    }
    map
}
