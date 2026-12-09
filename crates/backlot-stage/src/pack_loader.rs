use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{
    linter::{discover_pack_body_profile_sockets, lint_manifest_with_externals, LintSeverity},
    manifest::{parse_manifest_toml, PackManifest},
};

/// Maximum permitted byte size of a `manifest.toml` file (4 MiB).
pub const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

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

/// A single pack manifest that failed reading, parsing, dependency resolution, or linting
/// and was isolated without preventing healthy packs from loading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QuarantinedPack {
    pub pack_id: Option<String>,
    pub path: PathBuf,
    pub issues: Vec<PackLoadIssue>,
}

/// Result of fault-tolerant pack loading: healthy dependency-sorted packs + quarantined packs.
#[derive(Debug, Clone)]
pub struct QuarantinedPackSet {
    pub loaded: LoadedPackSet,
    pub quarantined: Vec<QuarantinedPack>,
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
    if fs::symlink_metadata(dir).is_ok_and(|m| m.is_file()) {
        return Ok(vec![dir.to_path_buf()]);
    }
    if dir.is_dir() {
        let direct = dir.join("manifest.toml");
        if fs::symlink_metadata(&direct).is_ok_and(|m| m.is_file()) {
            return Ok(vec![direct]);
        }
    }

    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let candidate = entry.path().join("manifest.toml");
            if fs::symlink_metadata(&candidate).is_ok_and(|m| m.is_file()) {
                paths.push(candidate);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn read_manifest_bounded(path: &Path) -> io::Result<String> {
    let file = fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("manifest exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"),
        ));
    }
    let mut buf = Vec::new();
    file.take(MAX_MANIFEST_BYTES.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > MAX_MANIFEST_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("manifest exceeds maximum size of {MAX_MANIFEST_BYTES} bytes"),
        ));
    }
    String::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn file_mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Load, parse, dependency-sort, and lint all packs discovered under `dir`.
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

        let content = match read_manifest_bounded(path) {
            Ok(c) => c,
            Err(err) => {
                issues.push(PackLoadIssue {
                    code: "E0225",
                    pack_id: None,
                    path: Some(path_str),
                    message: format!("failed to read manifest: {err}"),
                    hint: Some("Ensure `manifest.toml` is readable UTF-8 within size limits.".into()),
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

        id_to_path
            .entry(manifest.pack.id.clone())
            .or_insert_with(|| path.clone());
        manifests.push(manifest);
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

    // Lint packs in dependency order, accumulating bone_masks, contact_profiles, and sockets from already-loaded packs.
    let mut accumulated_masks: BTreeSet<String> = BTreeSet::new();
    let mut accumulated_profiles: BTreeSet<String> = BTreeSet::new();
    let mut accumulated_sockets: BTreeSet<String> = BTreeSet::new();
    let mut lint_issues = Vec::new();
    for manifest in &sorted {
        let pack_path = id_to_path.get(&manifest.pack.id);
        let path_str = pack_path.map(|p| p.display().to_string());
        let bp_sockets = pack_path
            .and_then(|p| p.parent())
            .map(discover_pack_body_profile_sockets)
            .unwrap_or_default();
        let mut effective_sockets = accumulated_sockets.clone();
        effective_sockets.extend(bp_sockets.iter().cloned());
        for li in lint_manifest_with_externals(
            manifest,
            &accumulated_masks,
            &accumulated_profiles,
            &effective_sockets,
        ) {
            if li.severity == LintSeverity::Error {
                lint_issues.push(PackLoadIssue {
                    code: "E0225",
                    pack_id: Some(manifest.pack.id.clone()),
                    path: path_str.clone(),
                    message: format!("[{}] {}: {}", li.code, li.field, li.message),
                    hint: li.hint,
                });
            }
        }
        for mask_name in manifest.bone_masks.keys() {
            accumulated_masks.insert(format!("{}:{mask_name}", manifest.pack.id));
            accumulated_masks.insert(mask_name.clone());
        }
        for profile_name in manifest.contact_profiles.keys() {
            accumulated_profiles.insert(format!("{}:{profile_name}", manifest.pack.id));
            accumulated_profiles.insert(profile_name.clone());
        }
        for socket_name in manifest.sockets.keys() {
            if !socket_name.contains(':') {
                accumulated_sockets.insert(format!("{}:{socket_name}", manifest.pack.id));
            }
            accumulated_sockets.insert(socket_name.clone());
        }
        for socket_name in bp_sockets {
            if !socket_name.contains(':') {
                accumulated_sockets.insert(format!("{}:{socket_name}", manifest.pack.id));
            }
            accumulated_sockets.insert(socket_name);
        }
        for bp in &manifest.body_profiles {
            for socket_name in bp.sockets.keys() {
                if !socket_name.contains(':') {
                    accumulated_sockets.insert(format!("{}:{socket_name}", manifest.pack.id));
                }
                accumulated_sockets.insert(socket_name.clone());
            }
        }
    }

    if !lint_issues.is_empty() {
        return Err(lint_issues);
    }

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

/// Fault-tolerant pack loader that quarantines broken packs (bad TOML, duplicate IDs,
/// invalid SemVer, missing deps, version mismatches, conflicts, cycles, or lint errors)
/// and transitively quarantines their dependents while loading all healthy packs in
/// deterministic topological order.
pub fn load_packs_quarantined(dir: &Path) -> Result<QuarantinedPackSet, PackLoadIssue> {
    let paths = discover_manifest_paths(dir).map_err(|err| PackLoadIssue {
        code: "E0225",
        pack_id: None,
        path: Some(dir.display().to_string()),
        message: format!("failed to scan pack directory: {err}"),
        hint: Some("Verify the directory exists and is readable.".into()),
    })?;

    let mut quarantined: Vec<QuarantinedPack> = Vec::new();
    let mut candidates: BTreeMap<String, (PathBuf, PackManifest)> = BTreeMap::new();
    let mut latest_mtime_ms = 0u64;

    for path in &paths {
        let path_str = path.display().to_string();
        if let Ok(meta) = fs::metadata(path) {
            latest_mtime_ms = latest_mtime_ms.max(file_mtime_ms(&meta));
        }

        let content = match read_manifest_bounded(path) {
            Ok(c) => c,
            Err(err) => {
                quarantined.push(QuarantinedPack {
                    pack_id: None,
                    path: path.clone(),
                    issues: vec![PackLoadIssue {
                        code: "E0225",
                        pack_id: None,
                        path: Some(path_str),
                        message: format!("failed to read manifest: {err}"),
                        hint: Some(
                            "Ensure `manifest.toml` is readable UTF-8 within size limits.".into(),
                        ),
                    }],
                });
                continue;
            }
        };

        let manifest = match parse_manifest_toml(&content) {
            Ok(m) => m,
            Err(err) => {
                quarantined.push(QuarantinedPack {
                    pack_id: None,
                    path: path.clone(),
                    issues: vec![PackLoadIssue {
                        code: "E0225",
                        pack_id: None,
                        path: Some(path_str),
                        message: err.to_string(),
                        hint: Some(
                            "Check TOML syntax and ensure all keys match `schemas/manifest.schema.json`."
                                .into(),
                        ),
                    }],
                });
                continue;
            }
        };

        let id = manifest.pack.id.clone();
        if candidates.contains_key(&id) {
            quarantined.push(QuarantinedPack {
                pack_id: Some(id.clone()),
                path: path.clone(),
                issues: vec![PackLoadIssue {
                    code: "E0223",
                    pack_id: Some(id.clone()),
                    path: Some(path_str),
                    message: format!("duplicate pack id `{id}` across pack set"),
                    hint: Some("Give each pack in the directory a unique `pack.id`.".into()),
                }],
            });
            continue;
        }
        candidates.insert(id, (path.clone(), manifest));
    }

    let ordered_packs: Vec<(PathBuf, PackManifest)> = loop {
        let mut newly_quarantined: BTreeMap<String, Vec<PackLoadIssue>> = BTreeMap::new();
        let mut versions: BTreeMap<String, Version> = BTreeMap::new();

        for (id, (path, pack)) in &candidates {
            match Version::parse(&pack.pack.version) {
                Ok(ver) => {
                    versions.insert(id.clone(), ver);
                }
                Err(err) => {
                    newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                        code: "E0221",
                        pack_id: Some(id.clone()),
                        path: Some(path.display().to_string()),
                        message: format!("invalid SemVer version `{}`: {err}", pack.pack.version),
                        hint: Some("Use strict SemVer 2.0.0 such as `1.0.0`.".into()),
                    });
                }
            }
        }

        for (id, (path, pack)) in &candidates {
            let path_str = path.display().to_string();
            for (dep_id, req_str) in &pack.dependencies {
                let req = match VersionReq::parse(req_str) {
                    Ok(r) => r,
                    Err(err) => {
                        newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                            code: "E0221",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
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
                        newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                            code: "E0221",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
                            message: format!(
                                "pack `{id}` requires `{dep_id}` {req_str}, found {dep_ver}"
                            ),
                            hint: Some(
                                "Update the dependency pack to a compatible SemVer version.".into(),
                            ),
                        });
                    }
                    None if !candidates.contains_key(dep_id) => {
                        newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                            code: "E0220",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
                            message: format!(
                                "pack `{id}` requires missing or quarantined dependency `{dep_id}` ({req_str})"
                            ),
                            hint: Some(
                                "Install a healthy compatible dependency pack in the packs directory."
                                    .into(),
                            ),
                        });
                    }
                    None => {}
                }
            }

            for (conf_id, req_str) in &pack.conflicts {
                let req = match VersionReq::parse(req_str) {
                    Ok(r) => r,
                    Err(err) => {
                        newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                            code: "E0221",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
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
                        newly_quarantined.entry(id.clone()).or_default().push(PackLoadIssue {
                            code: "E0222",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
                            message: format!(
                                "pack `{id}` conflicts with installed `{conf_id}` {conf_ver} ({req_str})"
                            ),
                            hint: Some("Remove or disable one of the conflicting packs.".into()),
                        });
                    }
                }
            }
        }

        if !newly_quarantined.is_empty() {
            for (id, issues) in newly_quarantined {
                if let Some((path, _)) = candidates.remove(&id) {
                    quarantined.push(QuarantinedPack {
                        pack_id: Some(id),
                        path,
                        issues,
                    });
                }
            }
            continue;
        }

        // Kahn's topological sort on remaining candidates.
        let mut in_degree: BTreeMap<String, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for id in candidates.keys() {
            in_degree.insert(id.clone(), 0);
        }
        for (id, (_, pack)) in &candidates {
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
        let mut ordered_ids = Vec::with_capacity(candidates.len());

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

        if ordered_ids.len() != candidates.len() {
            let cycle_ids: Vec<String> = in_degree
                .into_iter()
                .filter_map(|(id, deg)| if deg > 0 { Some(id) } else { None })
                .collect();
            let cycle_desc = cycle_ids.join(", ");
            for id in cycle_ids {
                if let Some((path, _)) = candidates.remove(&id) {
                    quarantined.push(QuarantinedPack {
                        pack_id: Some(id.clone()),
                        path: path.clone(),
                        issues: vec![PackLoadIssue {
                            code: "E0224",
                            pack_id: Some(id),
                            path: Some(path.display().to_string()),
                            message: format!("dependency cycle detected among packs: {cycle_desc}"),
                            hint: Some(
                                "Break the circular `[dependencies]` edge between these packs."
                                    .into(),
                            ),
                        }],
                    });
                }
            }
            continue;
        }

        // Lint in topological order; quarantine any pack with LintSeverity::Error.
        let mut accumulated_masks: BTreeSet<String> = BTreeSet::new();
        let mut accumulated_profiles: BTreeSet<String> = BTreeSet::new();
        let mut accumulated_sockets: BTreeSet<String> = BTreeSet::new();
        let mut lint_failed: BTreeMap<String, Vec<PackLoadIssue>> = BTreeMap::new();
        for id in &ordered_ids {
            if let Some((path, manifest)) = candidates.get(id) {
                let path_str = path.display().to_string();
                let bp_sockets = path
                    .parent()
                    .map(discover_pack_body_profile_sockets)
                    .unwrap_or_default();
                let mut effective_sockets = accumulated_sockets.clone();
                effective_sockets.extend(bp_sockets.iter().cloned());
                let mut err_issues = Vec::new();
                for li in lint_manifest_with_externals(
                    manifest,
                    &accumulated_masks,
                    &accumulated_profiles,
                    &effective_sockets,
                ) {
                    if li.severity == LintSeverity::Error {
                        err_issues.push(PackLoadIssue {
                            code: "E0225",
                            pack_id: Some(id.clone()),
                            path: Some(path_str.clone()),
                            message: format!("[{}] {}: {}", li.code, li.field, li.message),
                            hint: li.hint,
                        });
                    }
                }
                if !err_issues.is_empty() {
                    lint_failed.insert(id.clone(), err_issues);
                } else {
                    for mask_name in manifest.bone_masks.keys() {
                        accumulated_masks.insert(format!("{}:{mask_name}", manifest.pack.id));
                        accumulated_masks.insert(mask_name.clone());
                    }
                    for profile_name in manifest.contact_profiles.keys() {
                        accumulated_profiles.insert(format!("{}:{profile_name}", manifest.pack.id));
                        accumulated_profiles.insert(profile_name.clone());
                    }
                    for socket_name in manifest.sockets.keys() {
                        if !socket_name.contains(':') {
                            accumulated_sockets.insert(format!("{}:{socket_name}", manifest.pack.id));
                        }
                        accumulated_sockets.insert(socket_name.clone());
                    }
                    for socket_name in bp_sockets {
                        if !socket_name.contains(':') {
                            accumulated_sockets.insert(format!("{}:{socket_name}", manifest.pack.id));
                        }
                        accumulated_sockets.insert(socket_name);
                    }
                    for bp in &manifest.body_profiles {
                        for socket_name in bp.sockets.keys() {
                            if !socket_name.contains(':') {
                                accumulated_sockets
                                    .insert(format!("{}:{socket_name}", manifest.pack.id));
                            }
                            accumulated_sockets.insert(socket_name.clone());
                        }
                    }
                }
            }
        }

        if !lint_failed.is_empty() {
            for (id, issues) in lint_failed {
                if let Some((path, _)) = candidates.remove(&id) {
                    quarantined.push(QuarantinedPack {
                        pack_id: Some(id),
                        path,
                        issues,
                    });
                }
            }
            continue;
        }

        let mut ordered = Vec::with_capacity(ordered_ids.len());
        for id in ordered_ids {
            if let Some(entry) = candidates.remove(&id) {
                ordered.push(entry);
            }
        }
        break ordered;
    };

    let mut packs = Vec::with_capacity(ordered_packs.len());
    let mut manifest_paths = Vec::with_capacity(ordered_packs.len());
    for (path, pack) in ordered_packs {
        manifest_paths.push(path);
        packs.push(pack);
    }

    Ok(QuarantinedPackSet {
        loaded: LoadedPackSet {
            packs,
            manifest_paths,
            latest_mtime_ms,
        },
        quarantined,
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

    /// Record the current directory fingerprint as the baseline so the first poll does not double-reload.
    pub fn prime(&mut self) {
        self.last_fingerprints = collect_fingerprints(&self.dir);
        self.has_polled = true;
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

    pub fn poll_reload_quarantined(&mut self) -> Option<Result<QuarantinedPackSet, PackLoadIssue>> {
        let current = collect_fingerprints(&self.dir);
        if self.has_polled && current == self.last_fingerprints {
            return None;
        }
        self.has_polled = true;
        self.last_fingerprints = current;
        Some(load_packs_quarantined(&self.dir))
    }
}

fn collect_fingerprints(dir: &Path) -> BTreeMap<PathBuf, (u128, u64)> {
    let mut map = BTreeMap::new();
    let Ok(paths) = discover_manifest_paths(dir) else {
        return map;
    };
    for path in paths {
        record_file_fingerprint(&path, &mut map);
        if let Some(pack_dir) = path.parent() {
            for (subdir, ext) in [("clips", "bclip"), ("sdfs", "bsdf")] {
                let asset_dir = pack_dir.join(subdir);
                if fs::symlink_metadata(&asset_dir).is_ok_and(|m| m.is_dir()) {
                    collect_ext_fingerprints(&asset_dir, ext, &mut map);
                }
            }
        }
    }
    map
}

fn collect_ext_fingerprints(dir: &Path, ext: &str, map: &mut BTreeMap<PathBuf, (u128, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            collect_ext_fingerprints(&path, ext, map);
        } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some(ext) {
            record_file_fingerprint(&path, map);
        }
    }
}

fn record_file_fingerprint(path: &Path, map: &mut BTreeMap<PathBuf, (u128, u64)>) {
    let fp = match fs::metadata(path) {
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
    map.insert(path.to_path_buf(), fp);
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEALTHY_PACK_TOML: &str = r#"
schema_version = 1
[pack]
id = "acme.healthy"
name = "Healthy"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "idle"
display_name = "Idle"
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
"#;

    #[test]
    fn load_packs_quarantined_isolates_broken_toml_while_loading_healthy_pack() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_quarantine_toml_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("healthy")).unwrap();
        fs::create_dir_all(tmp.join("broken")).unwrap();

        fs::write(tmp.join("healthy/manifest.toml"), HEALTHY_PACK_TOML).unwrap();
        fs::write(tmp.join("broken/manifest.toml"), "not = [valid toml").unwrap();

        let res = load_packs_quarantined(&tmp).unwrap();
        assert_eq!(res.loaded.packs.len(), 1);
        assert_eq!(res.loaded.packs[0].pack.id, "acme.healthy");
        assert_eq!(res.quarantined.len(), 1);
        assert_eq!(res.quarantined[0].path, tmp.join("broken/manifest.toml"));
        assert!(res.quarantined[0].pack_id.is_none());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_packs_quarantined_transitively_quarantines_dependents_of_broken_pack() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_quarantine_dep_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("healthy")).unwrap();
        fs::create_dir_all(tmp.join("bad_base")).unwrap();
        fs::create_dir_all(tmp.join("dependent")).unwrap();

        fs::write(tmp.join("healthy/manifest.toml"), HEALTHY_PACK_TOML).unwrap();
        // Fails lint (E0201 invalid pack id + E0203 empty scenes/overrides).
        fs::write(
            tmp.join("bad_base/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.bad-base"
name = "Bad Base"
version = "1.0.0"
"#,
        )
        .unwrap();
        fs::write(
            tmp.join("dependent/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.dependent"
name = "Dependent"
version = "1.0.0"
[dependencies]
"acme.bad-base" = "^1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "dep_scene"
display_name = "Dep"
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

        let res = load_packs_quarantined(&tmp).unwrap();
        assert_eq!(res.loaded.packs.len(), 1);
        assert_eq!(res.loaded.packs[0].pack.id, "acme.healthy");

        let q_ids: BTreeSet<String> = res
            .quarantined
            .iter()
            .filter_map(|q| q.pack_id.clone())
            .collect();
        assert!(q_ids.contains("acme.bad-base"));
        assert!(q_ids.contains("acme.dependent"));
        assert_eq!(q_ids.len(), 2);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn load_packs_from_dir_accumulates_external_sockets_and_allows_bodymod_override() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_sockets_loader_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("framework")).unwrap();
        fs::create_dir_all(tmp.join("bodymod")).unwrap();
        fs::create_dir_all(tmp.join("addon")).unwrap();

        fs::write(
            tmp.join("framework/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "my.framework"
name = "Framework"
version = "1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
proxy_part = "head"
[[scenes]]
id = "base"
display_name = "Base"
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

        fs::write(
            tmp.join("bodymod/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.bodymod"
name = "Body Mod"
version = "1.0.0"
[dependencies]
"my.framework" = "^1.0.0"
[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.12, -0.04]
proxy_part = "head"
"#,
        )
        .unwrap();

        fs::write(
            tmp.join("addon/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.addon"
name = "Addon"
version = "1.0.0"
[dependencies]
"my.framework" = "^1.0.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
[[scenes]]
id = "addon"
display_name = "Addon"
entry_node = "n1"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "n1"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "a@b"
  anim_clip = "c2"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "my.framework:mouth_center"
"#,
        )
        .unwrap();

        let loaded = load_packs_from_dir(&tmp).expect("cross-pack sockets and bodymod override must load");
        assert_eq!(loaded.packs.len(), 3);
        let snap = crate::ManifestSnapshot::compile(1, &loaded.packs);
        assert!((snap.resolve_socket("my.framework", "mouth_center").unwrap().offset_local[1] - (-0.12)).abs() < 1e-6);

        let _ = fs::remove_dir_all(&tmp);
    }
}
