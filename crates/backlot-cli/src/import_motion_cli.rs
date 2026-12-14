use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
};

use backlot_bridge::{
    bone_id_to_name, bone_name_to_id,
    bones::{PH_L_HAND, PH_R_HAND, SKEL_L_HAND, SKEL_R_HAND},
    resolve_bone_id, write_file_atomic_with_backup, RigCalibration,
};
use backlot_stage::{
    audit_pack_set, audit_prop_contracts, import_motion_to_bclip, lint_manifest,
    manifest::KeyframeKind, parse_bvh_str, parse_manifest_toml, parse_pose_json_str,
    render_imported_manifest_toml, AuditConfig, AuditMatrixMode, Bclip, BclipLibrary,
    LintSeverity, MotionImportOptions, PackManifest, SourceUpAxis, MAX_MOTION_IMPORT_BYTES,
};

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

#[derive(Debug, Clone, Default, clap::Args)]
pub struct MappingArgs {
    /// Override a source label with a canonical bone. Repeat for additional joints.
    #[arg(long, value_name = "SOURCE=SKEL_Bone")]
    map_joint: Vec<String>,
    /// Require a unique ancestor-to-descendant chain of canonical names. Repeat for more chains.
    #[arg(long, value_name = "SKEL_Parent,SKEL_Child,...")]
    require_chain: Vec<String>,
}

impl MappingArgs {
    fn apply(&self, opts: &mut MotionImportOptions) -> Result<(), String> {
        for pair in &self.map_joint {
            let (source, destination) = pair
                .rsplit_once('=')
                .ok_or_else(|| format!("expected --map-joint SOURCE=SKEL_Bone, got '{pair}'"))?;
            if opts.joint_map.insert(source.trim().into(), destination.trim().into()).is_some() {
                return Err(format!("repeated --map-joint for '{source}'"));
            }
        }
        opts.required_chains = self.require_chain.iter()
            .map(|chain| chain.split(',').map(|bone| bone.trim().to_owned()).collect())
            .collect();
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ImportMotionArgs {
    pub mapping: MappingArgs,
    pub input: PathBuf,
    pub out: PathBuf,
    pub clip_id: Option<String>,
    pub fps: Option<u16>,
    pub scale: Option<f32>,
    pub up_axis: String,
    pub looping: bool,
    pub no_skate_fix: bool,
    pub no_rom_clamp: bool,
    pub emit_manifest: Option<PathBuf>,
    pub validate_manifest: Option<PathBuf>,
    pub rig_calibration: Option<PathBuf>,
    pub pack_id: String,
}

pub fn cmd_import_motion(args: &ImportMotionArgs, format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("import-motion");
    let input_str = args.input.display().to_string();
    let out_str = args.out.display().to_string();

    let up_axis = match args.up_axis.trim().to_ascii_lowercase().as_str() {
        "y" | "y_up" | "yup" => SourceUpAxis::YUpRh,
        "z" | "z_up" | "zup" => SourceUpAxis::ZUpRh,
        other => {
            report.push(Diagnostic {
                code: "E0701".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: Some("up_axis".into()),
                message: format!("unsupported `--up-axis` '{other}' (expected `y` or `z`)"),
                hint: Some("Pass `--up-axis y` for BVH/Mixamo/SMPL or `--up-axis z` for Z-up exports.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let meta = match fs::metadata(&args.input) {
        Ok(m) => m,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0701".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: None,
                message: format!("failed to read input motion file metadata: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    if meta.len() as usize > MAX_MOTION_IMPORT_BYTES {
        report.push(Diagnostic {
            code: "E0701".into(),
            severity: Severity::Error,
            path: Some(input_str),
            field: None,
            message: format!(
                "input file size {} bytes exceeds MAX_MOTION_IMPORT_BYTES ({MAX_MOTION_IMPORT_BYTES})",
                meta.len()
            ),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let raw = match fs::read_to_string(&args.input) {
        Ok(s) => s,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0701".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: None,
                message: format!("failed to read input motion file: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let ext = args
        .input
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let parsed = match ext.as_str() {
        "bvh" => parse_bvh_str(&raw),
        "json" => parse_pose_json_str(&raw),
        _ => {
            report.push(Diagnostic {
                code: "E0701".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: None,
                message: format!(
                    "unsupported motion file extension '.{ext}' (expected `.bvh` or `.json`)"
                ),
                hint: Some("Supply a `.bvh` or SMPL/video-pose `.json` file.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let parsed = match parsed {
        Ok(p) => p,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0702".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: None,
                message: format!("failed to parse motion capture: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let default_clip_id = args
        .out
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("imported_clip")
        .to_string();
    let clip_id = args
        .clip_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(default_clip_id);

    let mut opts = MotionImportOptions {
        clip_id: clip_id.clone(),
        up_axis,
        scale_override: args.scale,
        target_fps: args.fps,
        looping: args.looping,
        eliminate_foot_skate: !args.no_skate_fix,
        enforce_rom_limits: !args.no_rom_clamp,
        ..Default::default()
    };

    if let Err(message) = args.mapping.apply(&mut opts) {
        report.push(Diagnostic {
            code: "E0703".into(),
            severity: Severity::Error,
            path: Some(input_str),
            field: Some("map_joint".into()),
            message,
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let res = match import_motion_to_bclip(&parsed, &opts) {
        Ok(r) => r,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0703".into(),
                severity: Severity::Error,
                path: Some(input_str),
                field: None,
                message: format!("motion import pipeline failed: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    for source in &res.report.unmapped_animated_joints {
        report.push(Diagnostic {
            code: "W0710".into(),
            severity: Severity::Warning,
            path: Some(input_str.clone()),
            field: Some("unmapped_animated_joints".into()),
            message: format!("unmapped animated joint '{source}' has no output track"),
            hint: Some("Supply --map-joint SOURCE=SKEL_Bone or confirm this is a partial clip.".into()),
        });
    }
    for duplicate in &res.report.duplicate_destinations {
        report.push(Diagnostic {
            code: "W0711".into(),
            severity: Severity::Warning,
            path: Some(input_str.clone()),
            field: Some("duplicate_destinations".into()),
            message: format!(
                "duplicate destination '{}': kept '{}' [joint {}], dropped '{}' [joint {}, animated={}]",
                duplicate.destination, duplicate.kept_source, duplicate.kept_index,
                duplicate.dropped_source, duplicate.dropped_index, duplicate.dropped_animated
            ),
            hint: Some("Use --map-joint to disambiguate the source labels.".into()),
        });
    }

    let bytes = match res.bclip.try_to_bytes() {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0704".into(),
                severity: Severity::Error,
                path: Some(out_str),
                field: None,
                message: format!("failed to encode `.bclip`: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    if let Some(parent) = args.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = fs::create_dir_all(parent) {
            report.push(Diagnostic {
                code: "E0705".into(),
                severity: Severity::Error,
                path: Some(out_str),
                field: None,
                message: format!("failed to create output directory {}: {e}", parent.display()),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    if let Err(e) = write_file_atomic_with_backup(&args.out, &bytes) {
        report.push(Diagnostic {
            code: "E0705".into(),
            severity: Severity::Error,
            path: Some(out_str),
            field: None,
            message: format!("failed to write `.bclip` atomically: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    report.push(Diagnostic {
        code: "I0700".into(),
        severity: Severity::Info,
        path: Some(args.out.display().to_string()),
        field: None,
        message: format!(
            "imported `{}` -> `{}` ({} frames @ {} fps, scale={:.4}, mapped_bones={}, contacts={}, pre_skate={:.2}mm, post_skate={:.2}mm, rom_clamps={}, interaction_mesh=[nodes={}, bones={}, edges={}, tets={}])",
            args.input.display(),
            args.out.display(),
            res.report.frame_count,
            res.report.fps,
            res.report.scale_used,
            res.report.mapped_bones.len(),
            res.report.contact_intervals.len(),
            res.report.pre_skate_max_mm,
            res.report.post_skate_max_mm,
            res.report.rom_clamps_applied,
            res.report.interaction_mesh_nodes,
            res.report.interaction_mesh_bones,
            res.report.interaction_mesh_edges,
            res.report.interaction_mesh_tets
        ),
        hint: None,
    });

    let calib: Option<RigCalibration> = if let Some(calib_path) = &args.rig_calibration {
        match load_and_validate_rig_calibration(calib_path, &res.report.mapped_bones, &mut report)
        {
            Ok(c) => Some(c),
            Err(()) => {
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    if let Some(manifest_path) = &args.emit_manifest {
        let clip_rel = compute_relative_clip_path(manifest_path, &args.out);
        let scene_id = clip_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let manifest_toml =
            render_imported_manifest_toml(&args.pack_id, &scene_id, &clip_rel, &res.report);

        let parsed_manifest = match parse_manifest_toml(&manifest_toml) {
            Ok(m) => m,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0706".into(),
                    severity: Severity::Error,
                    path: Some(manifest_path.display().to_string()),
                    field: None,
                    message: format!("generated manifest failed parse: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        let lint_issues = lint_manifest(&parsed_manifest);
        let errors: Vec<_> = lint_issues
            .iter()
            .filter(|i| matches!(i.severity, LintSeverity::Error))
            .collect();
        if !errors.is_empty() {
            report.push(Diagnostic {
                code: "E0706".into(),
                severity: Severity::Error,
                path: Some(manifest_path.display().to_string()),
                field: None,
                message: format!("generated manifest failed lint_manifest: {errors:?}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }

        if let Some(parent) = manifest_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = write_file_atomic_with_backup(manifest_path, manifest_toml.as_bytes()) {
            report.push(Diagnostic {
                code: "E0707".into(),
                severity: Severity::Error,
                path: Some(manifest_path.display().to_string()),
                field: None,
                message: format!("failed to write manifest.toml: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
        report.push(Diagnostic {
            code: "I0701".into(),
            severity: Severity::Info,
            path: Some(manifest_path.display().to_string()),
            field: None,
            message: format!(
                "emitted lint-clean manifest.toml for pack `{}` referencing `{clip_rel}`",
                args.pack_id
            ),
            hint: None,
        });

        if !validate_manifest_with_bclip(
            manifest_path,
            &parsed_manifest,
            &res.bclip,
            &args.out,
            calib.as_ref(),
            &mut report,
        ) {
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    if let Some(val_manifest_path) = &args.validate_manifest {
        let raw_manifest = match fs::read_to_string(val_manifest_path) {
            Ok(s) => s,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0709".into(),
                    severity: Severity::Error,
                    path: Some(val_manifest_path.display().to_string()),
                    field: None,
                    message: format!("failed to read `--validate-manifest` file: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        let parsed_manifest = match parse_manifest_toml(&raw_manifest) {
            Ok(m) => m,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0709".into(),
                    severity: Severity::Error,
                    path: Some(val_manifest_path.display().to_string()),
                    field: None,
                    message: format!("failed to parse `--validate-manifest` TOML: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        if !validate_manifest_with_bclip(
            val_manifest_path,
            &parsed_manifest,
            &res.bclip,
            &args.out,
            calib.as_ref(),
            &mut report,
        ) {
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

fn load_and_validate_rig_calibration(
    calib_path: &Path,
    mapped_bones: &[u16],
    report: &mut DiagnosticReport,
) -> Result<RigCalibration, ()> {
    let path_str = calib_path.display().to_string();
    let raw = fs::read_to_string(calib_path).map_err(|e| {
        report.push(Diagnostic {
            code: "E0708".into(),
            severity: Severity::Error,
            path: Some(path_str.clone()),
            field: Some("rig_calibration".into()),
            message: format!("failed to read RigCalibration JSON: {e}"),
            hint: Some("Export `rig_calibration.json` via `backlot-cli live export-rig-calibration`.".into()),
        });
    })?;
    let calib: RigCalibration =
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| {
            report.push(Diagnostic {
                code: "E0708".into(),
                severity: Severity::Error,
                path: Some(path_str.clone()),
                field: Some("rig_calibration".into()),
                message: format!("failed to parse RigCalibration JSON: {e}"),
                hint: None,
            });
        })?;
    if calib.bones.is_empty() {
        report.push(Diagnostic {
            code: "E0708".into(),
            severity: Severity::Error,
            path: Some(path_str),
            field: Some("rig_calibration.bones".into()),
            message: "RigCalibration contains zero calibrated bones".into(),
            hint: Some("Ensure `rig_calibration.json` was exported from a live biped actor.".into()),
        });
        return Err(());
    }

    let mut covered_canon_ids = BTreeSet::new();
    for bone in &calib.bones {
        if let Some(cid) = bone.canonical_bone_id {
            covered_canon_ids.insert(cid);
        }
        if let Some(cid) = bone_name_to_id(&bone.name) {
            covered_canon_ids.insert(cid);
        }
    }

    let missing_bones: Vec<String> = mapped_bones
        .iter()
        .filter(|bid| !covered_canon_ids.contains(bid))
        .map(|bid| {
            bone_id_to_name(*bid)
                .map(str::to_string)
                .unwrap_or_else(|| format!("bone#{bid}"))
        })
        .collect();
    if !missing_bones.is_empty() {
        report.push(Diagnostic {
            code: "E0708".into(),
            severity: Severity::Error,
            path: Some(path_str),
            field: Some("rig_calibration.bones".into()),
            message: format!(
                "RigCalibration is missing {} canonical bone(s) required by imported clip: {}",
                missing_bones.len(),
                missing_bones.join(", ")
            ),
            hint: Some("Verify the target ped rig profile covers all imported clip tracks.".into()),
        });
        return Err(());
    }

    report.push(Diagnostic {
        code: "I0702".into(),
        severity: Severity::Info,
        path: Some(path_str),
        field: Some("rig_calibration".into()),
        message: format!(
            "RigCalibration verified: all {} imported bone(s) covered (calibrated_bones={}, prop_sockets={}, landmarks={})",
            mapped_bones.len(),
            calib.bones.len(),
            calib.prop_sockets.len(),
            calib.landmarks.len()
        ),
        hint: None,
    });
    Ok(calib)
}

fn validate_manifest_with_bclip(
    manifest_path: &Path,
    manifest: &PackManifest,
    imported_bclip: &Bclip,
    out_bclip_path: &Path,
    calib: Option<&RigCalibration>,
    report: &mut DiagnosticReport,
) -> bool {
    let manifest_str = manifest_path.display().to_string();
    let mut ok = true;

    for issue in lint_manifest(manifest) {
        let sev = match issue.severity {
            LintSeverity::Error => {
                ok = false;
                Severity::Error
            }
            LintSeverity::Warning => Severity::Warning,
        };
        report.push(Diagnostic {
            code: if sev == Severity::Error {
                "E0709".into()
            } else {
                "W0709".into()
            },
            severity: sev,
            path: Some(manifest_str.clone()),
            field: Some(issue.field),
            message: issue.message,
            hint: issue.hint,
        });
    }

    for prop_issue in audit_prop_contracts(std::slice::from_ref(manifest)) {
        ok = false;
        report.push(Diagnostic {
            code: "E0709".into(),
            severity: Severity::Error,
            path: Some(manifest_str.clone()),
            field: Some(prop_issue.field),
            message: prop_issue.message,
            hint: Some(prop_issue.hint),
        });
    }

    if let Some(cal) = calib {
        let landmark_ids: BTreeSet<&str> = cal.landmarks.iter().map(|l| l.id.as_str()).collect();
        for (sock_name, sock) in &manifest.sockets {
            if let Some(lm) = sock.anchor_landmark.as_deref() {
                if !landmark_ids.contains(lm) {
                    ok = false;
                    report.push(Diagnostic {
                        code: "E0708".into(),
                        severity: Severity::Error,
                        path: Some(manifest_str.clone()),
                        field: Some(format!("sockets.{sock_name}.anchor_landmark")),
                        message: format!(
                            "socket `{sock_name}` references anchor_landmark `{lm}` missing from RigCalibration"
                        ),
                        hint: Some("Export a RigCalibration containing `landmarks` for this ped or remove the unknown landmark.".into()),
                    });
                }
            }
            if sock.prop_dimensions_m.is_none() {
                if let Some(prop_model) = sock.prop_model.as_deref() {
                    if let Some(cal_geom) =
                        cal.prop_geometries.iter().find(|g| g.model_name == prop_model)
                    {
                        let authored = sock
                            .segment_radii_m
                            .first()
                            .copied()
                            .or(sock.entry_radius_m);
                        if let Some(r) = authored.filter(|v| v.is_finite()) {
                            let diff_mm = (r - cal_geom.radius_m).abs() * 1000.0;
                            if diff_mm > 5.0 {
                                ok = false;
                                report.push(Diagnostic {
                                    code: "E0709".into(),
                                    severity: Severity::Error,
                                    path: Some(manifest_str.clone()),
                                    field: Some(format!("sockets.{sock_name}")),
                                    message: format!(
                                        "socket `{sock_name}` radius {r:.4}m disagrees with RigCalibration PropGeometry `{prop_model}` radius {:.4}m by {diff_mm:.1}mm (> 5.0mm)",
                                        cal_geom.radius_m
                                    ),
                                    hint: Some("Align socket radius / `prop_dimensions_m` with calibrated prop geometry.".into()),
                                });
                            }
                        }
                    }
                }
            }
        }

        let prop_socket_names: BTreeSet<&str> =
            cal.prop_sockets.iter().map(|p| p.name.as_str()).collect();
        for scene in &manifest.scenes {
            for node in &scene.nodes {
                for (k_idx, kf) in node.keyframes.iter().enumerate() {
                    if kf.kind != KeyframeKind::PropAttach {
                        continue;
                    }
                    if kf.params.get("detach").and_then(|v| v.as_bool()).unwrap_or(false) {
                        continue;
                    }
                    let bone_name = kf
                        .params
                        .get("bone")
                        .and_then(|v| v.as_str())
                        .unwrap_or("SKEL_R_Hand");
                    let bid = resolve_bone_id(bone_name);
                    let required_ph = if bid == SKEL_L_HAND || bid == PH_L_HAND {
                        Some("PH_L_Hand")
                    } else if bid == SKEL_R_HAND || bid == PH_R_HAND {
                        Some("PH_R_Hand")
                    } else {
                        None
                    };
                    if let Some(ph_name) = required_ph {
                        if !prop_socket_names.contains(ph_name) {
                            ok = false;
                            report.push(Diagnostic {
                                code: "E0708".into(),
                                severity: Severity::Error,
                                path: Some(manifest_str.clone()),
                                field: Some(format!(
                                    "scenes.{}.{}.keyframes[{k_idx}].params.bone",
                                    scene.id, node.id
                                )),
                                message: format!(
                                    "prop_attach requires `{ph_name}` in RigCalibration.prop_sockets, which is missing"
                                ),
                                hint: Some("Export `prop_sockets` in RigCalibration or attach to a calibrated hand socket.".into()),
                            });
                        }
                    }
                }
            }
        }
    }

    let mut clips = BclipLibrary::new();
    let manifest_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let clips_dir = manifest.assets.clips_dir.as_deref().unwrap_or("clips");
    if manifest_dir.join(clips_dir).is_dir() {
        let _ = clips.load_dir_for_pack(&manifest.pack.id, manifest_dir, clips_dir);
    }

    let clip_arc = Arc::new(imported_bclip.clone());
    let rel_clip = compute_relative_clip_path(manifest_path, out_bclip_path);
    clips.insert_for_pack(&manifest.pack.id, &rel_clip, Arc::clone(&clip_arc));
    if let Some(fname) = out_bclip_path.file_name().and_then(|s| s.to_str()) {
        for scene in &manifest.scenes {
            for node in &scene.nodes {
                for clip in &node.clips {
                    if let Some(bp) = clip.bclip_path.as_deref() {
                        if bp.ends_with(fname) {
                            clips.insert_for_pack(&manifest.pack.id, bp, Arc::clone(&clip_arc));
                        }
                    }
                }
            }
        }
    }

    let mut cfg = AuditConfig {
        mode: AuditMatrixMode::Fast,
        ..AuditConfig::default()
    };
    cfg.pack_base_dirs
        .insert(manifest.pack.id.clone(), manifest_dir.to_path_buf());
    let audit_report = audit_pack_set(std::slice::from_ref(manifest), Some(&clips), &cfg);
    if !audit_report.passed {
        ok = false;
        for scene in &audit_report.scenes {
            for pair in &scene.pairs {
                if !pair.passed {
                    report.push(Diagnostic {
                        code: "E0709".into(),
                        severity: Severity::Error,
                        path: Some(manifest_str.clone()),
                        field: Some(format!("{}:{} [{} -> {}]", scene.pack_id, scene.scene_id, pair.initiator_build, pair.target_build)),
                        message: format!(
                            "fast audit failed for imported motion against manifest: {}",
                            if pair.issues.is_empty() {
                                "unspecified audit failure".to_string()
                            } else {
                                pair.issues.join("; ")
                            }
                        ),
                        hint: Some("Inspect contact_anchor spacing, socket offsets, or clip ROM/penetration before launching RDR2.exe.".into()),
                    });
                    break;
                }
            }
        }
    } else if ok {
        report.push(Diagnostic {
            code: "I0703".into(),
            severity: Severity::Info,
            path: Some(manifest_str),
            field: None,
            message: format!(
                "validated manifest `{}` + imported `.bclip`: lint clean, {} scene(s), {}/{} pair(s) passed fast audit",
                manifest.pack.id,
                audit_report.total_scenes,
                audit_report.passed_pairs,
                audit_report.total_pairs
            ),
            hint: None,
        });
    }

    ok
}

fn compute_relative_clip_path(manifest_path: &Path, out_bclip: &Path) -> String {
    let manifest_dir = manifest_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if let Ok(rel) = out_bclip.strip_prefix(manifest_dir) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    let name = out_bclip
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("imported_clip.bclip");
    format!("clips/{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::Bclip;

    #[test]
    fn cli_import_motion_exports_bclip_and_clean_manifest_for_bvh_and_json() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_import_motion_cli_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let bvh_path = dir.join("sample.bvh");
        let bvh = "\
HIERARCHY
ROOT Hips
{
  OFFSET 0.0 95.0 0.0
  CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
  JOINT Spine
  {
    OFFSET 0.0 18.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT Head
    {
      OFFSET 0.0 30.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
    JOINT LeftHand
    {
      OFFSET 30.0 10.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
    JOINT RightHand
    {
      OFFSET -30.0 10.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
  }
  JOINT LeftUpLeg
  {
    OFFSET 10.0 -5.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT LeftLeg
    {
      OFFSET 0.0 -45.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
      JOINT LeftFoot
      {
        OFFSET 0.0 -39.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
      }
    }
  }
  JOINT RightUpLeg
  {
    OFFSET -10.0 -5.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT RightLeg
    {
      OFFSET 0.0 -45.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
      JOINT RightFoot
      {
        OFFSET 0.0 -39.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
      }
    }
  }
}
MOTION
Frames: 4
Frame Time: 0.0333333
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
";
        fs::write(&bvh_path, bvh).expect("write bvh");

        let pack_dir = dir.join("pack");
        let bclip_out = pack_dir.join("clips/walk.bclip");
        let manifest_out = pack_dir.join("manifest.toml");

        let rc = cmd_import_motion(
            &ImportMotionArgs {
                mapping: MappingArgs::default(),
                input: bvh_path,
                out: bclip_out.clone(),
                clip_id: Some("walk_bvh".into()),
                fps: None,
                scale: None,
                up_axis: "y".into(),
                looping: true,
                no_skate_fix: false,
                no_rom_clamp: false,
                emit_manifest: Some(manifest_out.clone()),
                validate_manifest: None,
                rig_calibration: None,
                pack_id: "backlot.imported.test".into(),
            },
            OutputFormat::Json,
        );
        assert_eq!(rc, ExitCode::SUCCESS);
        let bclip = Bclip::load_from_file(&bclip_out).expect("load exported bclip");
        assert_eq!(bclip.header.frame_count, 4);
        let manifest_raw = fs::read_to_string(&manifest_out).expect("read manifest");
        let manifest = parse_manifest_toml(&manifest_raw).expect("parse manifest");
        let lint = lint_manifest(&manifest);
        assert!(
            !lint.iter().any(|i| matches!(i.severity, LintSeverity::Error)),
            "lint errors: {lint:?}"
        );

        let json_path = dir.join("pose.json");
        let json = r#"{
            "fps": 30.0,
            "up_axis": "y",
            "joints": [
                { "name": "pelvis", "parent": null, "offset": [0.0, 0.95, 0.0] },
                { "name": "spine2", "parent": "pelvis", "offset": [0.0, 0.25, 0.0] },
                { "name": "left_ankle", "parent": "pelvis", "offset": [0.1, -0.95, 0.0] }
            ],
            "frames": [
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.05, 0.0, 0.0] } },
                { "root_pos": [0.0, 0.95, 0.0], "axis_angle": { "spine2": [0.08, 0.0, 0.0] } }
            ]
        }"#;
        fs::write(&json_path, json).expect("write json");
        let json_bclip_out = dir.join("pose.bclip");
        let rc_json = cmd_import_motion(
            &ImportMotionArgs {
                mapping: MappingArgs::default(),
                input: json_path,
                out: json_bclip_out.clone(),
                clip_id: None,
                fps: None,
                scale: None,
                up_axis: "y".into(),
                looping: false,
                no_skate_fix: false,
                no_rom_clamp: false,
                emit_manifest: None,
                validate_manifest: None,
                rig_calibration: None,
                pack_id: "backlot.imported.test".into(),
            },
            OutputFormat::Human,
        );
        assert_eq!(rc_json, ExitCode::SUCCESS);
        let json_bclip = Bclip::load_from_file(&json_bclip_out).expect("load json bclip");
        assert_eq!(json_bclip.header.frame_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cli_import_motion_validates_manifest_and_rig_calibration() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_import_motion_val_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        let bvh_path = dir.join("sample.bvh");
        let bvh = "\
HIERARCHY
ROOT Hips
{
  OFFSET 0.0 95.0 0.0
  CHANNELS 6 Xposition Yposition Zposition Zrotation Xrotation Yrotation
  JOINT Spine
  {
    OFFSET 0.0 18.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT Head
    {
      OFFSET 0.0 30.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
    JOINT LeftHand
    {
      OFFSET 30.0 10.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
    JOINT RightHand
    {
      OFFSET -30.0 10.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
    }
  }
  JOINT LeftUpLeg
  {
    OFFSET 10.0 -5.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT LeftLeg
    {
      OFFSET 0.0 -45.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
      JOINT LeftFoot
      {
        OFFSET 0.0 -39.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
      }
    }
  }
  JOINT RightUpLeg
  {
    OFFSET -10.0 -5.0 0.0
    CHANNELS 3 Zrotation Xrotation Yrotation
    JOINT RightLeg
    {
      OFFSET 0.0 -45.0 0.0
      CHANNELS 3 Zrotation Xrotation Yrotation
      JOINT RightFoot
      {
        OFFSET 0.0 -39.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
      }
    }
  }
}
MOTION
Frames: 4
Frame Time: 0.0333333
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
0.0 95.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 0 0
";
        fs::write(&bvh_path, bvh).expect("write bvh");

        let calib_path = dir.join("rdr2_calib.json");
        fs::write(
            &calib_path,
            include_str!("../../../schemas/fixtures/rdr2_human_calibration.json"),
        )
        .expect("write calib");

        let pack_dir = dir.join("valid_pack");
        fs::create_dir_all(pack_dir.join("clips")).unwrap();
        let valid_bclip = pack_dir.join("clips/stand_idle.bclip");
        let valid_manifest = pack_dir.join("manifest.toml");
        fs::write(
            &valid_manifest,
            r#"
schema_version = 1
[pack]
id = "acme.import-val-ok"
name = "Import Validation OK"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.10, -0.02]
kind = "corridor"
entry_radius_m = 0.024

[[scenes]]
id = "stand_idle"
display_name = "Stand Idle"
entry_node = "idle"
[[scenes.roles]]
slot = "actor"
[[scenes.nodes]]
id = "idle"
duration_sec = 0.25
looping = true
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "t@imp"
  anim_clip = "stand_idle"
  bclip_path = "clips/stand_idle.bclip"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.25
"#,
        )
        .unwrap();

        // 1. Valid manifest + full RDR2 RigCalibration -> PASSES.
        let rc_ok = cmd_import_motion(
            &ImportMotionArgs {
                mapping: MappingArgs::default(),
                input: bvh_path.clone(),
                out: valid_bclip,
                clip_id: Some("stand_idle".into()),
                fps: None,
                scale: None,
                up_axis: "y".into(),
                looping: true,
                no_skate_fix: false,
                no_rom_clamp: false,
                emit_manifest: None,
                validate_manifest: Some(valid_manifest),
                rig_calibration: Some(calib_path.clone()),
                pack_id: "acme.import-val-ok".into(),
            },
            OutputFormat::Json,
        );
        assert_eq!(rc_ok, ExitCode::SUCCESS);

        // 2. Bad prop/socket contract manifest -> FAILS cleanly.
        let bad_manifest = pack_dir.join("bad_manifest.toml");
        fs::write(
            &bad_manifest,
            r#"
schema_version = 1
[pack]
id = "acme.import-val-bad"
name = "Import Validation Bad"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
entry_radius_m = 0.022
offset_local = [0.03, -0.05, 0.04]

[[scenes]]
id = "stand_idle"
display_name = "Stand Idle"
entry_node = "idle"
[[scenes.roles]]
slot = "actor"
[[scenes.nodes]]
id = "idle"
duration_sec = 0.25
looping = true
  [[scenes.nodes.clips]]
  role = "actor"
  anim_dict = "t@imp"
  anim_clip = "stand_idle"
  bclip_path = "clips/stand_idle.bclip"
  bone_mask = "full"
  blend_in_sec = 0.25
  blend_out_sec = 0.25
"#,
        )
        .unwrap();
        let rc_bad_manifest = cmd_import_motion(
            &ImportMotionArgs {
                mapping: MappingArgs::default(),
                input: bvh_path.clone(),
                out: dir.join("out2.bclip"),
                clip_id: Some("stand_idle".into()),
                fps: None,
                scale: None,
                up_axis: "y".into(),
                looping: true,
                no_skate_fix: false,
                no_rom_clamp: false,
                emit_manifest: None,
                validate_manifest: Some(bad_manifest),
                rig_calibration: Some(calib_path),
                pack_id: "acme.import-val-bad".into(),
            },
            OutputFormat::Json,
        );
        assert_eq!(rc_bad_manifest, ExitCode::FAILURE);

        // 3. RigCalibration missing bones -> FAILS cleanly.
        let empty_calib_path = dir.join("empty_calib.json");
        let empty_calib = RigCalibration::default();
        fs::write(
            &empty_calib_path,
            serde_json::to_string(&empty_calib).unwrap(),
        )
        .unwrap();
        let rc_bad_calib = cmd_import_motion(
            &ImportMotionArgs {
                mapping: MappingArgs::default(),
                input: bvh_path,
                out: dir.join("out3.bclip"),
                clip_id: None,
                fps: None,
                scale: None,
                up_axis: "y".into(),
                looping: false,
                no_skate_fix: false,
                no_rom_clamp: false,
                emit_manifest: None,
                validate_manifest: None,
                rig_calibration: Some(empty_calib_path),
                pack_id: "acme.import-val-bad".into(),
            },
            OutputFormat::Json,
        );
        assert_eq!(rc_bad_calib, ExitCode::FAILURE);

        let _ = fs::remove_dir_all(&dir);
    }
}
