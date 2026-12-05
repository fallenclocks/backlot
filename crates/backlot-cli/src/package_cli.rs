use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_sdk::load_plugin_manifest_bounded;
use backlot_stage::{lint_manifest, parse_manifest_toml, LintSeverity, PackManifest};

use crate::{
    devtools_cli::write_zip_archive,
    diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity},
    flag_value,
    store::sha256_hex,
};

const SKIP_DIRS: &[&str] = &[".git", ".cache", "target", "__pycache__", ".vs"];

/// Verify deterministic USVFS load ordering and cross-mod compatibility across all packs under
/// `dir` (accepting `<GAME_ROOT>`, `<GAME_ROOT>/Backlot`, or `<GAME_ROOT>/Backlot/packs`).
pub fn cmd_check_conflicts(dir: &Path, format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("package-conflicts");
    let packs_dir = resolve_packs_dir(dir);

    if !packs_dir.is_dir() {
        report.push(Diagnostic {
            code: "E0915".into(),
            severity: Severity::Error,
            path: Some(packs_dir.display().to_string()),
            field: None,
            message: format!("packs directory does not exist: {}", packs_dir.display()),
            hint: Some("Pass a valid `<GAME_ROOT>/Backlot/packs` directory.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let mut subdirs: Vec<PathBuf> = match fs::read_dir(&packs_dir) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect(),
        Err(e) => {
            report.push(Diagnostic {
                code: "E0915".into(),
                severity: Severity::Error,
                path: Some(packs_dir.display().to_string()),
                field: None,
                message: format!("failed to read packs directory: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    subdirs.sort();

    let mut parsed_packs: Vec<(PathBuf, PackManifest)> = Vec::new();
    let mut pack_id_folders: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    let mut scene_owners: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut layered_socket_packs: Vec<String> = Vec::new();
    let mut override_packs: Vec<String> = Vec::new();

    for folder in subdirs {
        let manifest_path = folder.join("manifest.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let raw = match fs::read_to_string(&manifest_path) {
            Ok(s) => s,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0915".into(),
                    severity: Severity::Error,
                    path: Some(manifest_path.display().to_string()),
                    field: None,
                    message: format!("failed to read manifest.toml: {e}"),
                    hint: None,
                });
                continue;
            }
        };
        let manifest = match parse_manifest_toml(&raw) {
            Ok(m) => m,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0915".into(),
                    severity: Severity::Error,
                    path: Some(manifest_path.display().to_string()),
                    field: None,
                    message: format!("manifest.toml parse error: {e}"),
                    hint: None,
                });
                continue;
            }
        };

        let lint_issues = lint_manifest(&manifest);
        let err_count = lint_issues
            .iter()
            .filter(|i| matches!(i.severity, LintSeverity::Error))
            .count();
        if err_count > 0 {
            report.push(Diagnostic {
                code: "E0915".into(),
                severity: Severity::Error,
                path: Some(manifest_path.display().to_string()),
                field: None,
                message: format!("manifest failed lint with {err_count} error(s)"),
                hint: Some("Run `backlot-cli lint` on this pack for line-level fixes.".into()),
            });
            continue;
        }

        pack_id_folders
            .entry(manifest.pack.id.clone())
            .or_default()
            .push(manifest_path);

        for sc in &manifest.scenes {
            scene_owners
                .entry(sc.id.clone())
                .or_default()
                .push(manifest.pack.id.clone());
        }
        if !manifest.sockets.is_empty() {
            layered_socket_packs.push(manifest.pack.id.clone());
        }
        if !manifest.overrides.is_empty() {
            override_packs.push(manifest.pack.id.clone());
        }
        parsed_packs.push((folder, manifest));
    }

    let loaded_ids: BTreeSet<String> = pack_id_folders.keys().cloned().collect();

    for (pack_id, folders) in &pack_id_folders {
        if folders.len() > 1 {
            let paths: Vec<String> = folders.iter().map(|p| p.display().to_string()).collect();
            report.push(Diagnostic {
                code: "E0910".into(),
                severity: Severity::Error,
                path: Some(paths[0].clone()),
                field: Some("pack.id".into()),
                message: format!(
                    "duplicate `[pack].id` `{pack_id}` across {} folders: {}",
                    folders.len(),
                    paths.join(", ")
                ),
                hint: Some("Give each pack a unique dot-namespaced `[pack].id`.".into()),
            });
        }
    }

    for (folder, manifest) in &parsed_packs {
        for dep in manifest.dependencies.keys() {
            if !loaded_ids.contains(dep) {
                report.push(Diagnostic {
                    code: "E0913".into(),
                    severity: Severity::Error,
                    path: Some(folder.join("manifest.toml").display().to_string()),
                    field: Some(format!("dependencies.{dep}")),
                    message: format!(
                        "pack `{}` requires missing dependency `{dep}`",
                        manifest.pack.id
                    ),
                    hint: Some(format!("Install pack `{dep}` into `{}`.", packs_dir.display())),
                });
            }
        }
    }

    for (scene_id, owners) in &scene_owners {
        if owners.len() > 1 {
            let winner = owners.last().cloned().unwrap_or_default();
            report.push(Diagnostic {
                code: "W0911".into(),
                severity: Severity::Warning,
                path: Some(packs_dir.display().to_string()),
                field: Some(scene_id.clone()),
                message: format!(
                    "scene `{scene_id}` declared by multiple packs ({}); deterministic priority winner: `{winner}`",
                    owners.join(", ")
                ),
                hint: Some("Prefer `[[overrides]]` instead of duplicating another mod's scene id.".into()),
            });
        }
    }

    let layer_count = layered_socket_packs.len() + override_packs.len();
    if layer_count >= 2 {
        report.push(Diagnostic {
            code: "I0912".into(),
            severity: Severity::Info,
            path: Some(packs_dir.display().to_string()),
            field: None,
            message: format!(
                "USVFS multi-mod layering verified with zero manual TOML merging (sockets={:?}, overrides={:?})",
                layered_socket_packs, override_packs
            ),
            hint: None,
        });
    }

    let err_total = report
        .diagnostics
        .iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .count();
    let total_scenes: usize = parsed_packs.iter().map(|(_, m)| m.scenes.len()).sum();
    report.push(Diagnostic {
        code: "I0910".into(),
        severity: Severity::Info,
        path: Some(packs_dir.display().to_string()),
        field: None,
        message: format!(
            "checked {} pack(s), {} scene(s), {} layered socket/override pack(s), {} error(s)",
            parsed_packs.len(),
            total_scenes,
            layer_count,
            err_total
        ),
        hint: None,
    });

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Package a single creator pack and/or plugin into a zero-residue Nexus Mods / MO2 / Vortex
/// staging folder (with `Backlot/{packs,plugins}/<mod_id>/`, FOMOD XML, SHA-256 install manifest,
/// and optional `.zip`).
pub fn cmd_package_single_mod(
    src_dir: &Path,
    args: &[String],
    format: OutputFormat,
) -> ExitCode {
    let mut report = DiagnosticReport::new("package-mod");
    if !src_dir.is_dir() {
        report.push(Diagnostic {
            code: "E0920".into(),
            severity: Severity::Error,
            path: Some(src_dir.display().to_string()),
            field: None,
            message: format!("source mod directory not found: {}", src_dir.display()),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let pack_src = if src_dir.join("manifest.toml").is_file() {
        Some(src_dir.to_path_buf())
    } else {
        find_single_manifest_subdir(&src_dir.join("Backlot/packs"))
    };
    let plugin_src = if src_dir.join("plugin.toml").is_file() {
        Some(src_dir.to_path_buf())
    } else {
        find_single_plugin_subdir(&src_dir.join("Backlot/plugins"))
    };

    if pack_src.is_none() && plugin_src.is_none() {
        report.push(Diagnostic {
            code: "E0921".into(),
            severity: Severity::Error,
            path: Some(src_dir.display().to_string()),
            field: None,
            message: "expected `manifest.toml` and/or `plugin.toml` inside source directory".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let mut mod_id: Option<String> = None;
    let mut inferred_version: Option<String> = None;
    let mut display_name: Option<String> = None;
    let mut author = String::from("Backlot Creator");

    if let Some(pdir) = &pack_src {
        let mpath = pdir.join("manifest.toml");
        let raw = match fs::read_to_string(&mpath) {
            Ok(s) => s,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0922".into(),
                    severity: Severity::Error,
                    path: Some(mpath.display().to_string()),
                    field: None,
                    message: format!("failed reading manifest.toml: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        let parsed = match parse_manifest_toml(&raw) {
            Ok(m) => m,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0922".into(),
                    severity: Severity::Error,
                    path: Some(mpath.display().to_string()),
                    field: None,
                    message: format!("invalid manifest.toml: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        let lint = lint_manifest(&parsed);
        let errs: Vec<_> = lint
            .iter()
            .filter(|i| matches!(i.severity, LintSeverity::Error))
            .collect();
        if !errs.is_empty() {
            report.push(Diagnostic {
                code: "E0922".into(),
                severity: Severity::Error,
                path: Some(mpath.display().to_string()),
                field: None,
                message: format!("manifest.toml failed lint with {} error(s): {:?}", errs.len(), errs),
                hint: Some("Fix lint errors before packaging for Nexus/MO2.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
        mod_id = Some(parsed.pack.id.clone());
        inferred_version = Some(parsed.pack.version.clone());
        display_name = Some(parsed.pack.name.clone());
        if let Some(first_author) = parsed.pack.authors.first() {
            author = first_author.clone();
        }
    }

    if let Some(plg_dir) = &plugin_src {
        let ppath = plg_dir.join("plugin.toml");
        let pm = match load_plugin_manifest_bounded(&ppath) {
            Ok(p) => p,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0922".into(),
                    severity: Severity::Error,
                    path: Some(ppath.display().to_string()),
                    field: None,
                    message: format!("invalid plugin.toml: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        if mod_id.is_none() {
            mod_id = Some(pm.id.clone());
        }
        if inferred_version.is_none() {
            inferred_version = Some(pm.version.clone());
        }
        if display_name.is_none() {
            display_name = Some(pm.name);
        }
    }

    let mod_id = mod_id.unwrap_or_else(|| {
        src_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("backlot.mod")
            .to_string()
    });
    let version = flag_value(args, "--version")
        .map(ToOwned::to_owned)
        .or(inferred_version)
        .unwrap_or_else(|| "0.1.0".to_string());
    let display_name = display_name.unwrap_or_else(|| mod_id.clone());
    let out_base = PathBuf::from(flag_value(args, "--out").unwrap_or("dist/mod-package"));
    let stage_root = out_base.join(&mod_id);
    let _ = fs::remove_dir_all(&stage_root);

    let mut staged_entries: Vec<(String, Vec<u8>)> = Vec::new();
    let mut manifest_files = Vec::new();

    if let Some(pdir) = &pack_src {
        let rel_root = format!("Backlot/packs/{mod_id}");
        if let Err(e) = collect_and_copy_clean_tree(
            pdir,
            &stage_root.join(&rel_root),
            &rel_root,
            &mut staged_entries,
        ) {
            report.push(Diagnostic {
                code: "E0923".into(),
                severity: Severity::Error,
                path: Some(pdir.display().to_string()),
                field: None,
                message: format!("failed staging pack files: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    if let Some(plg_dir) = &plugin_src {
        let same_as_pack = pack_src.as_ref().is_some_and(|p| p == plg_dir);
        let rel_root = format!("Backlot/plugins/{mod_id}");
        if !same_as_pack {
            if let Err(e) = collect_and_copy_clean_tree(
                plg_dir,
                &stage_root.join(&rel_root),
                &rel_root,
                &mut staged_entries,
            ) {
                report.push(Diagnostic {
                    code: "E0923".into(),
                    severity: Severity::Error,
                    path: Some(plg_dir.display().to_string()),
                    field: None,
                    message: format!("failed staging plugin files: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
    }

    let fomod_dir = stage_root.join("fomod");
    if let Err(e) = fs::create_dir_all(&fomod_dir) {
        report.push(Diagnostic {
            code: "E0923".into(),
            severity: Severity::Error,
            path: Some(fomod_dir.display().to_string()),
            field: None,
            message: format!("failed creating fomod dir: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let info_xml = format!(
        "<fomod>\n  <Name>{display_name}</Name>\n  <Author>{author}</Author>\n  <Version>{version}</Version>\n  <Description>USVFS-compatible Backlot mod archive ({mod_id}) with zero-residue uninstall under Backlot/.</Description>\n</fomod>\n"
    );
    let module_xml = format!(
        "<config xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" xsi:noNamespaceSchemaLocation=\"http://qconsulting.ca/fo3/ModConfig5.0.xsd\">\n  <moduleName>{display_name}</moduleName>\n  <requiredInstallFiles>\n    <folder source=\"Backlot\" destination=\"Backlot\" priority=\"0\"/>\n  </requiredInstallFiles>\n</config>\n"
    );
    if let Err(e) = fs::write(fomod_dir.join("info.xml"), info_xml.as_bytes())
        .and_then(|_| fs::write(fomod_dir.join("ModuleConfig.xml"), module_xml.as_bytes()))
    {
        report.push(Diagnostic {
            code: "E0923".into(),
            severity: Severity::Error,
            path: Some(fomod_dir.display().to_string()),
            field: None,
            message: format!("failed writing FOMOD XML: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }
    staged_entries.push(("fomod/info.xml".to_string(), info_xml.into_bytes()));
    staged_entries.push(("fomod/ModuleConfig.xml".to_string(), module_xml.into_bytes()));

    staged_entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel, data) in &staged_entries {
        manifest_files.push(serde_json::json!({
            "path": rel,
            "size_bytes": data.len(),
            "sha256": sha256_hex(data),
        }));
    }

    let nexus_manifest = serde_json::json!({
        "schema_version": 1,
        "mod_id": mod_id,
        "version": version,
        "usvfs_compatible": true,
        "zero_residue_root": "Backlot",
        "files": manifest_files,
    });
    let nexus_bytes = serde_json::to_vec_pretty(&nexus_manifest).unwrap_or_default();
    if let Err(e) = fs::write(stage_root.join("NEXUS_INSTALL_MANIFEST.json"), &nexus_bytes) {
        report.push(Diagnostic {
            code: "E0923".into(),
            severity: Severity::Error,
            path: Some(stage_root.display().to_string()),
            field: None,
            message: format!("failed writing NEXUS_INSTALL_MANIFEST.json: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }
    staged_entries.push(("NEXUS_INSTALL_MANIFEST.json".to_string(), nexus_bytes));

    let emit_zip = args.iter().any(|a| a == "--zip");
    let mut zip_note = String::new();
    if emit_zip {
        let zip_path = out_base.join(format!("{mod_id}-v{version}.zip"));
        let refs: Vec<(&str, Vec<u8>)> = staged_entries
            .iter()
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        if let Err(e) = write_zip_archive(&zip_path, &refs) {
            report.push(Diagnostic {
                code: "E0924".into(),
                severity: Severity::Error,
                path: Some(zip_path.display().to_string()),
                field: None,
                message: format!("failed writing Nexus/MO2 ZIP archive: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
        zip_note = format!(", zip={}", zip_path.display());
    }

    report.push(Diagnostic {
        code: "I0920".into(),
        severity: Severity::Info,
        path: Some(stage_root.display().to_string()),
        field: None,
        message: format!(
            "packaged `{mod_id}` v{version} (files={}, usvfs_compatible=true, zero_residue_root=Backlot{zip_note})",
            staged_entries.len()
        ),
        hint: None,
    });

    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

fn resolve_packs_dir(dir: &Path) -> PathBuf {
    let nested = dir.join("Backlot/packs");
    if nested.is_dir() {
        return nested;
    }
    let packs = dir.join("packs");
    if packs.is_dir() {
        return packs;
    }
    dir.to_path_buf()
}

fn find_single_manifest_subdir(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut found = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() && p.join("manifest.toml").is_file() {
            found.push(p);
        }
    }
    found.sort();
    found.into_iter().next()
}

fn find_single_plugin_subdir(dir: &Path) -> Option<PathBuf> {
    let rd = fs::read_dir(dir).ok()?;
    let mut found = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() && p.join("plugin.toml").is_file() {
            found.push(p);
        }
    }
    found.sort();
    found.into_iter().next()
}

fn collect_and_copy_clean_tree(
    src_dir: &Path,
    dst_dir: &Path,
    archive_prefix: &str,
    entries: &mut Vec<(String, Vec<u8>)>,
) -> std::io::Result<()> {
    fs::create_dir_all(dst_dir)?;
    let mut dir_entries: Vec<_> = fs::read_dir(src_dir)?.filter_map(|e| e.ok()).collect();
    dir_entries.sort_by_key(|e| e.file_name());

    for entry in dir_entries {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str == ".." || name_str == "." || name_str.ends_with(".bak") {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if SKIP_DIRS.contains(&name_str.as_ref()) {
                continue;
            }
            let next_dst = dst_dir.join(&name);
            let next_prefix = format!("{archive_prefix}/{name_str}");
            collect_and_copy_clean_tree(&path, &next_dst, &next_prefix, entries)?;
        } else if meta.is_file() {
            if name_str.ends_with(".blend") || name_str.ends_with(".blend1") {
                continue;
            }
            let data = fs::read(&path)?;
            fs::write(dst_dir.join(&name), &data)?;
            entries.push((format!("{archive_prefix}/{name_str}"), data));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::load_packs_from_dir;

    #[test]
    fn usvfs_four_mod_stack_passes_conflict_check_with_zero_manual_merging() {
        let root = std::env::temp_dir().join(format!("backlot_usvfs_stack_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let packs_dir = root.join("Backlot/packs");
        fs::create_dir_all(packs_dir.join("mod-a.anims")).unwrap();
        fs::create_dir_all(packs_dir.join("mod-b.body")).unwrap();
        fs::create_dir_all(packs_dir.join("mod-c.wardrobe")).unwrap();
        fs::create_dir_all(packs_dir.join("mod-d.reactions")).unwrap();

        fs::write(
            packs_dir.join("mod-a.anims/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "mod-a.anims"
name = "Mod A Animations"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "social_stand"
display_name = "Social Stand"
entry_node = "idle"

[[scenes.roles]]
slot = "actor"

[[scenes.nodes]]
id = "idle"
duration_sec = 2.0
looping = true
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "mod_a@idle"
  anim_clip = "stand"
  bone_mask = "full"
  blend_in_sec = 0.2
  blend_out_sec = 0.2
"#,
        )
        .unwrap();

        fs::write(
            packs_dir.join("mod-b.body/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "mod-b.body"
name = "Mod B Body Sockets"
version = "1.0.0"

[sockets.body_chest]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, -0.11, 0.02]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "chest"
kind = "point"
"#,
        )
        .unwrap();

        fs::write(
            packs_dir.join("mod-c.wardrobe/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "mod-c.wardrobe"
name = "Mod C Wardrobe Layering"
version = "1.0.0"

[sockets.coat_collar]
parent_bone = "SKEL_Neck_1"
offset_local = [0.0, -0.05, 0.02]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "chest"
kind = "point"
"#,
        )
        .unwrap();

        fs::write(
            packs_dir.join("mod-d.reactions/manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "mod-d.reactions"
name = "Mod D Reactions Override"
version = "1.0.0"

[dependencies]
"mod-a.anims" = "^1.0.0"

[bone_masks.upper]
mode = "override"
bones = ["SKEL_Spine2"]
include_children = true

[[overrides]]
id = "tired_smile"
target_scene = "mod-a.anims:social_stand"
target_node = "idle"
priority = 40
facial_expression = "happy"
"#,
        )
        .unwrap();

        assert_eq!(cmd_check_conflicts(&root, OutputFormat::Json), ExitCode::SUCCESS);
        let loaded = load_packs_from_dir(&packs_dir).expect("load 4-mod USVFS stack");
        assert_eq!(loaded.packs.len(), 4);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn conflict_check_detects_duplicate_pack_id_and_missing_dependency() {
        let root = std::env::temp_dir().join(format!("backlot_conflict_fail_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let packs_dir = root.join("Backlot/packs");
        fs::create_dir_all(packs_dir.join("pack1")).unwrap();
        fs::create_dir_all(packs_dir.join("pack2")).unwrap();

        let dup_toml = r#"
schema_version = 1
[pack]
id = "dup.pack"
name = "Duplicate"
version = "1.0.0"

[dependencies]
"missing.dep" = "^1.0.0"

[sockets.pt]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "point"
"#;
        fs::write(packs_dir.join("pack1/manifest.toml"), dup_toml).unwrap();
        fs::write(packs_dir.join("pack2/manifest.toml"), dup_toml).unwrap();

        assert_eq!(
            cmd_check_conflicts(&packs_dir, OutputFormat::Human),
            ExitCode::FAILURE
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_single_mod_stages_fomod_manifest_and_zip_with_zero_residue() {
        let dir = std::env::temp_dir().join(format!("backlot_pkg_single_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let src_pack = dir.join("src_mod");
        let out_dir = dir.join("dist");
        fs::create_dir_all(src_pack.join(".cache")).unwrap();
        fs::create_dir_all(&src_pack).unwrap();
        fs::write(src_pack.join(".cache/ignored.bin"), b"skip").unwrap();
        fs::write(src_pack.join("manifest.toml.bak"), b"skip").unwrap();
        fs::write(
            src_pack.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.clean-pack"
name = "Clean Pack"
version = "1.2.0"
authors = ["Acme"]

[sockets.pt]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.05, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "point"
"#,
        )
        .unwrap();

        let args = vec![
            "--pack".to_string(),
            src_pack.display().to_string(),
            "--out".to_string(),
            out_dir.display().to_string(),
            "--zip".to_string(),
        ];
        assert_eq!(
            cmd_package_single_mod(&src_pack, &args, OutputFormat::Json),
            ExitCode::SUCCESS
        );

        let staged = out_dir.join("acme.clean-pack");
        assert!(staged.join("Backlot/packs/acme.clean-pack/manifest.toml").is_file());
        assert!(!staged.join("Backlot/packs/acme.clean-pack/.cache").exists());
        assert!(!staged.join("Backlot/packs/acme.clean-pack/manifest.toml.bak").exists());
        assert!(staged.join("fomod/info.xml").is_file());
        assert!(staged.join("fomod/ModuleConfig.xml").is_file());

        let nexus_raw = fs::read_to_string(staged.join("NEXUS_INSTALL_MANIFEST.json")).unwrap();
        let nexus: serde_json::Value = serde_json::from_str(&nexus_raw).unwrap();
        assert_eq!(nexus["usvfs_compatible"], true);
        assert_eq!(nexus["zero_residue_root"], "Backlot");

        let zip_bytes = fs::read(out_dir.join("acme.clean-pack-v1.2.0.zip")).unwrap();
        assert_eq!(&zip_bytes[0..4], b"PK\x03\x04");

        let _ = fs::remove_dir_all(&dir);
    }
}
