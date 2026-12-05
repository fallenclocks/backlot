use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_bridge::write_file_atomic_with_backup;
use backlot_stage::{
    import_motion_to_bclip, lint_manifest, parse_bvh_str, parse_manifest_toml, parse_pose_json_str,
    render_imported_manifest_toml, LintSeverity, MotionImportOptions, SourceUpAxis,
    MAX_MOTION_IMPORT_BYTES,
};

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

#[derive(Debug, Clone)]
pub struct ImportMotionArgs {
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

    let opts = MotionImportOptions {
        clip_id: clip_id.clone(),
        up_axis,
        scale_override: args.scale,
        target_fps: args.fps,
        looping: args.looping,
        eliminate_foot_skate: !args.no_skate_fix,
        enforce_rom_limits: !args.no_rom_clamp,
        ..Default::default()
    };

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

        match parse_manifest_toml(&manifest_toml) {
            Ok(parsed_manifest) => {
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
            }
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
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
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
        OFFSET 0.0 -45.0 0.0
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
        OFFSET 0.0 -45.0 0.0
        CHANNELS 3 Zrotation Xrotation Yrotation
      }
    }
  }
}
MOTION
Frames: 4
Frame Time: 0.0333333
0.0 90.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 -30 0  0 15 0  0 15 0  0 -30 0  0 15 0
0.3 90.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 -30 0  0 15 0  0 15 0  0 -30 0  0 15 0
0.6 90.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 -30 0  0 15 0  0 15 0  0 -30 0  0 15 0
0.9 90.0 0.0 0 0 0  0 0 0  0 0 0  0 0 0  0 0 0  0 15 0  0 -30 0  0 15 0  0 15 0  0 -30 0  0 15 0
";
        fs::write(&bvh_path, bvh).expect("write bvh");

        let pack_dir = dir.join("pack");
        let bclip_out = pack_dir.join("clips/walk.bclip");
        let manifest_out = pack_dir.join("manifest.toml");

        let rc = cmd_import_motion(
            &ImportMotionArgs {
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
                pack_id: "backlot.imported.test".into(),
            },
            OutputFormat::Human,
        );
        assert_eq!(rc_json, ExitCode::SUCCESS);
        let json_bclip = Bclip::load_from_file(&json_bclip_out).expect("load json bclip");
        assert_eq!(json_bclip.header.frame_count, 2);

        let _ = fs::remove_dir_all(&dir);
    }
}
