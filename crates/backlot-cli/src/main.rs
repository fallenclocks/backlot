mod audit_cli;
mod calibrate_cli;
mod conformance;
mod devtools_cli;
mod diagnostics;
mod align_motion_cli;
mod motion_events_cli;
mod import_motion_cli;
mod live_cli;
mod live_cycle;
mod package_cli;
mod physics_test_cli;
mod qa_cli;
mod scaffold;
mod key_clip_cli;
mod smooth_clip_cli;
mod store;
mod studio;

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_bridge::{
    bone_id_to_name, diff_traces, hash_canonical_str, write_file_atomic_with_backup, GameBridge,
    MockBridge, SceneCommand, SkeletonMetrics, StampedCommand, TraceRecorder, TransformPod,
    WorldSnapshot,
};
use backlot_cast::{
    load_sidecar, save_sidecar_atomic, ActorSim, CustomMeterState, SimProposal,
};
use backlot_stage::{
    lint_manifest_in_dir, load_packs_from_dir, parse_manifest_toml, solve_pair_alignment_probe,
    AlignmentProbeReport, Bclip, LintSeverity, ManifestManager, SceneRunner,
};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use diagnostics::{
    extract_source_span_from_offset, find_source_span_for_needle, set_no_color, Diagnostic,
    DiagnosticReport, OutputFormat, Severity,
};

fn parse_format(args: &[String]) -> OutputFormat {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--format" && i + 1 < args.len() && args[i + 1] == "json" {
            return OutputFormat::Json;
        }
        i += 1;
    }
    OutputFormat::Human
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == flag {
            return Some(args[i + 1].as_str());
        }
        i += 1;
    }
    None
}

fn autofix_manifest_toml(raw: &str) -> (String, Vec<String>) {
    let mut fixes = Vec::new();
    let normalized = raw.replace("\r\n", "\n");
    if normalized != raw {
        fixes.push("normalized CRLF line endings to LF".to_string());
    }
    let mut lines: Vec<String> = normalized
        .lines()
        .map(|l| l.trim_end_matches([' ', '\t']).to_string())
        .collect();
    if normalized.lines().any(|l| l.ends_with([' ', '\t'])) {
        fixes.push("trimmed trailing whitespace".to_string());
    }

    let has_schema_version = lines.iter().any(|l| {
        let t = l.trim_start();
        !t.starts_with('#') && t.starts_with("schema_version") && t.contains('=')
    });
    if !has_schema_version {
        let insert_idx = lines
            .iter()
            .position(|l| !l.trim_start().starts_with("#:"))
            .unwrap_or(0);
        lines.insert(insert_idx, "schema_version = 1".to_string());
        fixes.push("inserted missing `schema_version = 1`".to_string());
    }

    let mut out_lines: Vec<String> = Vec::with_capacity(lines.len() + 2);
    let mut in_pack = false;
    let mut pack_seen = false;
    let mut has_pack_version = false;

    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if in_pack && !has_pack_version {
                out_lines.push("version = \"0.1.0\"".to_string());
                fixes.push("added missing `[pack].version = \"0.1.0\"`".to_string());
            }
            in_pack = trimmed == "[pack]";
            if in_pack {
                pack_seen = true;
            }
            out_lines.push(line);
            continue;
        }
        if in_pack {
            if trimmed.starts_with("version") && trimmed.contains('=') {
                has_pack_version = true;
            }
            if let Some(eq_pos) = line.find('=') {
                if line[..eq_pos].trim() == "id" {
                    let rhs = line[eq_pos + 1..].trim();
                    if let Some(stripped) = rhs.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                    {
                        let clean: String = stripped
                            .chars()
                            .map(|c| {
                                if c == ' ' || c == '_' {
                                    '-'
                                } else {
                                    c.to_ascii_lowercase()
                                }
                            })
                            .collect();
                        if clean != stripped {
                            out_lines.push(format!("id = \"{clean}\""));
                            fixes.push(format!("normalized `pack.id` from `{stripped}` to `{clean}`"));
                            continue;
                        }
                    }
                }
            }
        }
        out_lines.push(line);
    }
    if pack_seen && in_pack && !has_pack_version {
        out_lines.push("version = \"0.1.0\"".to_string());
        fixes.push("added missing `[pack].version = \"0.1.0\"`".to_string());
    }

    let mut out = out_lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    (out, fixes)
}

fn manifest_parse_diagnostic(
    source: &str,
    path: String,
    error: backlot_stage::ManifestParseError,
) -> (Diagnostic, Option<diagnostics::SourceSpan>) {
    use backlot_stage::ManifestParseError as Error;
    let (field, span, hint) = match &error {
        Error::Toml(e) => {
            let span = e.span().and_then(|range| {
                let len = source.get(range.clone())?.chars().count();
                extract_source_span_from_offset(source, range.start, len)
            });
            (None, span, "Check the highlighted TOML and the field type in schemas/manifest.schema.json.")
        }
        Error::UnsupportedSchemaVersion(_) => (
            Some("schema_version".to_owned()),
            None,
            "Use schema_version = 1 or 2 after checking the pack against schemas/manifest.schema.json.",
        ),
        Error::InvalidPairedHands(scene) => (
            Some(format!("{scene}.paired_hands")), None,
            "Use two different roles and hand bones in a schema v2 shared_origin pair. Keep both blends inside the clip and give each arm one controller.",
        ),
        Error::InvalidSharedOrigin(scene) => (
            Some(scene.clone()), None,
            "Use two open-ground roles and the reserved shared_origin_full_body mask only for shared_origin scenes.",
        ),
        Error::InvalidIntensityRateRange { field, .. } => (
            Some(field.clone()),
            None,
            "Set intensity_rate_range to [minimum, maximum] in ascending order within 0.1 to 4.0.",
        ),
    };
    (
        Diagnostic {
            code: "E0200".into(),
            severity: Severity::Error,
            path: Some(path),
            field,
            message: match &error {
                Error::Toml(e) if span.is_some() => format!("failed to parse manifest.toml: {}", e.message()),
                _ => error.to_string(),
            },
            hint: Some(hint.into()),
        },
        span,
    )
}

#[cfg(test)]
mod manifest_diagnostics_tests {
    use super::*;

    #[test]
    fn type_errors_keep_the_original_toml_location_and_character_width() {
        let source = "# pack\r\nschema_version = \"é\" # type mismatch\r\n";
        let error = parse_manifest_toml(source).unwrap_err();
        let (diag, span) = manifest_parse_diagnostic(source, "manifest.toml".into(), error);
        let span = span.unwrap();
        assert_eq!(diag.code, "E0200");
        assert_eq!((span.line, span.col, span.len), (2, 18, 3));
        assert!(!span.source_line.ends_with('\r'));
        assert!(diag.hint.as_ref().unwrap().contains("field type"));
        let mut report = DiagnosticReport::new("lint");
        report.push_with_span(diag, Some(span));
        let text = report.render_with_color(OutputFormat::Human, false);
        assert_eq!(text.matches('^').count(), 3);
        let line = text.lines().find(|s| s.contains("schema_version =")).unwrap();
        let marker = text.lines().find(|s| s.contains("^^^")).unwrap();
        assert_eq!(line.find('"'), marker.find('^'));
    }

    #[test]
    fn semantic_errors_offer_field_specific_repairs_without_guessing_lines() {
        use backlot_stage::ManifestParseError as Error;
        let (diag, span) = manifest_parse_diagnostic("", "manifest.toml".into(), Error::UnsupportedSchemaVersion(3));
        assert_eq!(diag.field.as_deref(), Some("schema_version"));
        assert!(diag.hint.unwrap().contains("1 or 2"));
        assert!(span.is_none());
        let field = "scenes[1].intensity_rate_range";
        let error = Error::InvalidIntensityRateRange {
            field: field.into(), lo: 2., hi: 1., reason: "minimum exceeds maximum",
        };
        let (diag, _) = manifest_parse_diagnostic("", "manifest.toml".into(), error);
        assert_eq!(diag.field.as_deref(), Some(field));
        assert!(diag.hint.unwrap().contains("ascending"));
    }
}

fn cmd_lint(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("lint");
    let fix_mode = args.iter().any(|a| a == "--fix");
    let body_profile_flag = args.iter().any(|a| a == "--body-profile");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli lint <manifest.toml | body_profile.toml | pack_dir> [--body-profile] [--fix] [--format human|json]".into(),
            hint: Some("Try `backlot-cli lint templates/sample-anim-pack` or `backlot-cli lint custom_body_profile.toml`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let mut path = PathBuf::from(target);
    if !path.is_dir() && (body_profile_flag || calibrate_cli::is_body_profile_filename(&path)) {
        let path_str = path.display().to_string();
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0003".into(),
                    severity: Severity::Error,
                    path: Some(path_str),
                    field: None,
                    message: format!("failed to read body profile: {e}"),
                    hint: Some("Pass a path to a `body_profile.toml` file.".into()),
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        return calibrate_cli::cmd_lint_body_profile(&path, &content, format);
    }
    if path.is_dir() && !path.join("manifest.toml").is_file() {
        match load_packs_from_dir(&path) {
            Ok(loaded) => {
                let summary: Vec<String> = loaded
                    .packs
                    .iter()
                    .map(|p| format!("{}@{}", p.pack.id, p.pack.version))
                    .collect();
                report.push(Diagnostic {
                    code: "I0200".into(),
                    severity: Severity::Info,
                    path: Some(path.display().to_string()),
                    field: None,
                    message: format!(
                        "loaded {} pack(s) in dependency order: {}",
                        loaded.packs.len(),
                        summary.join(", ")
                    ),
                    hint: None,
                });
            }
            Err(issues) => {
                for issue in issues {
                    report.push(Diagnostic {
                        code: issue.code.into(),
                        severity: Severity::Error,
                        path: issue.path,
                        field: issue.pack_id,
                        message: issue.message,
                        hint: issue.hint,
                    });
                }
            }
        }
        println!("{}", report.render(format));
        return if report.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }

    if path.is_dir() {
        path.push("manifest.toml");
    }
    let path_str = path.display().to_string();

    let mut content = match fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0003".into(),
                severity: Severity::Error,
                path: Some(path_str),
                field: None,
                message: format!("failed to read manifest: {e}"),
                hint: Some("Pass a path to `manifest.toml` or a pack directory containing one.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    if fix_mode {
        let (fixed, fixes) = autofix_manifest_toml(&content);
        if !fixes.is_empty() && fixed != content {
            match write_file_atomic_with_backup(&path, fixed.as_bytes()) {
                Ok(()) => {
                    report.push(Diagnostic {
                        code: "I0205".into(),
                        severity: Severity::Info,
                        path: Some(path_str.clone()),
                        field: None,
                        message: format!("applied {} autofix(es): {}", fixes.len(), fixes.join("; ")),
                        hint: Some("Original manifest saved cleanly as `.bak` sibling.".into()),
                    });
                    content = fixed;
                }
                Err(e) => report.push(Diagnostic {
                    code: "E0205".into(),
                    severity: Severity::Error,
                    path: Some(path_str.clone()),
                    field: None,
                    message: format!("failed to write autofixed manifest: {e}"),
                    hint: None,
                }),
            }
        }
    }

    let manifest = match parse_manifest_toml(&content) {
        Ok(m) => m,
        Err(e) => {
            let (diag, span) = manifest_parse_diagnostic(&content, path_str, e);
            report.push_with_span(diag, span);
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let pack_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let issues = lint_manifest_in_dir(&manifest, pack_dir);
    if issues.is_empty() {
        report.push(Diagnostic {
            code: "I0200".into(),
            severity: Severity::Info,
            path: Some(path_str),
            field: None,
            message: format!(
                "pack `{}@{}` passed linting ({} scene(s), {} bone mask(s))",
                manifest.pack.id,
                manifest.pack.version,
                manifest.scenes.len(),
                manifest.bone_masks.len()
            ),
            hint: None,
        });
    } else {
        for issue in issues {
            let span = find_source_span_for_needle(&content, &issue.field);
            report.push_with_span(
                Diagnostic {
                    code: issue.code.into(),
                    severity: match issue.severity {
                        LintSeverity::Error => Severity::Error,
                        LintSeverity::Warning => Severity::Warning,
                    },
                    path: Some(path_str.clone()),
                    field: Some(issue.field),
                    message: issue.message,
                    hint: issue.hint,
                },
                span,
            );
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn render_ik_svg(probe: &AlignmentProbeReport) -> String {
    let to_px = |p: [f32; 2]| -> (f32, f32) { (120.0 + p[0] * 240.0, 520.0 - p[1] * 240.0) };
    let draw_actor = |joints: &[(String, [f32; 2])], color: &str, label_right: bool| -> String {
        let mut s = String::new();
        let mut push_chain = |indices: &[usize]| {
            let pts: Vec<String> = indices
                .iter()
                .filter_map(|&idx| joints.get(idx))
                .map(|(_, p)| {
                    let (x, y) = to_px(*p);
                    format!("{x:.1},{y:.1}")
                })
                .collect();
            if pts.len() >= 2 {
                s.push_str(&format!(
                    "<polyline fill=\"none\" stroke=\"{color}\" stroke-width=\"4\" points=\"{}\" />\n",
                    pts.join(" ")
                ));
            }
        };
        if joints.len() >= 7 {
            // Actor rig: foot -> knee -> pelvis -> shoulder -> head, plus shoulder -> elbow -> hand.
            push_chain(&[0, 1, 2, 3, 4]);
            push_chain(&[3, 5, 6]);
        } else {
            let all: Vec<usize> = (0..joints.len()).collect();
            push_chain(&all);
        }
        let anchor = if label_right { "start" } else { "end" };
        let dx = if label_right { 8.0 } else { -8.0 };
        for (name, p) in joints {
            let (x, y) = to_px(*p);
            let dy = if !label_right && name == "hand" { -6.0 } else { 3.0 };
            s.push_str(&format!(
                "<circle cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"5\" fill=\"{color}\" /><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"{anchor}\" font-size=\"11\" fill=\"#222\">{name}</text>\n",
                x + dx,
                y + dy
            ));
        }
        s
    };

    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"480\" height=\"560\" viewBox=\"0 0 480 560\" style=\"background:#fafafa;font-family:monospace\">\n\
         <line x1=\"20\" y1=\"520\" x2=\"460\" y2=\"520\" stroke=\"#888\" stroke-dasharray=\"4,4\" />\n\
         <text x=\"20\" y=\"24\" font-size=\"13\" fill=\"#111\">IK Probe: pelvis_drop={:.1}mm knee={:.1}deg hand_err={:.2}mm</text>\n\
         {}{}</svg>\n",
        probe.pelvis_drop_mm,
        probe.knee_flex_deg,
        probe.hand_error_mm,
        draw_actor(&probe.actor_a_joints_2d, "#1d4ed8", false),
        draw_actor(&probe.actor_b_joints_2d, "#b91c1c", true),
    )
}

fn cmd_ik_probe(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("ik-probe");
    let preset = flag_value(args, "--preset").unwrap_or("6ft5-to-5ft0");
    let sep: f32 = flag_value(args, "--sep")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.55);
    let svg_path = flag_value(args, "--svg");

    let (actor_a, actor_b) = match preset {
        "6ft5-to-5ft0" => (SkeletonMetrics::preset_6ft5(), SkeletonMetrics::preset_5ft0()),
        "5ft0-to-6ft5" => (SkeletonMetrics::preset_5ft0(), SkeletonMetrics::preset_6ft5()),
        "avg-to-avg" => (SkeletonMetrics::preset_average(), SkeletonMetrics::preset_average()),
        "skinny-to-heavy" => (SkeletonMetrics::preset_skinny(), SkeletonMetrics::preset_heavy()),
        "heavy-to-skinny" => (SkeletonMetrics::preset_heavy(), SkeletonMetrics::preset_skinny()),
        "muscular-to-skinny" => (
            SkeletonMetrics::preset_muscular(),
            SkeletonMetrics::preset_skinny(),
        ),
        other => {
            report.push(Diagnostic {
                code: "E0301".into(),
                severity: Severity::Error,
                path: None,
                field: Some("--preset".into()),
                message: format!("unknown preset `{other}`"),
                hint: Some(
                    "Use `6ft5-to-5ft0`, `5ft0-to-6ft5`, `avg-to-avg`, `skinny-to-heavy`, `heavy-to-skinny`, or `muscular-to-skinny`."
                        .into(),
                ),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let probe = solve_pair_alignment_probe(actor_a, actor_b, sep, 0.0, true, 48.0, [0.0, 0.0, 0.0]);

    if probe.pole_flip_detected {
        report.push(Diagnostic {
            code: "E0302".into(),
            severity: Severity::Error,
            path: None,
            field: Some("pole_hint".into()),
            message: "pole-vector flip detected during IK solve".into(),
            hint: Some("Adjust bone-local pole_hint_bone offset away from limb axis.".into()),
        });
    }
    if probe.foot_penetration_mm > 1.0 {
        report.push(Diagnostic {
            code: "E0303".into(),
            severity: Severity::Error,
            path: None,
            field: Some("foot_penetration_mm".into()),
            message: format!(
                "foot ground penetration {:.2} mm exceeds 1.0 mm tolerance",
                probe.foot_penetration_mm
            ),
            hint: None,
        });
    }

    if let Some(svg_out) = svg_path {
        let svg = render_ik_svg(&probe);
        match fs::write(svg_out, svg) {
            Ok(()) => report.push(Diagnostic {
                code: "I0301".into(),
                severity: Severity::Info,
                path: Some(svg_out.into()),
                field: None,
                message: "exported 2D sagittal IK stick-figure SVG".into(),
                hint: None,
            }),
            Err(e) => report.push(Diagnostic {
                code: "E0004".into(),
                severity: Severity::Error,
                path: Some(svg_out.into()),
                field: None,
                message: format!("failed to write SVG: {e}"),
                hint: None,
            }),
        }
    }

    report.push(Diagnostic {
        code: "I0300".into(),
        severity: Severity::Info,
        path: None,
        field: Some(preset.into()),
        message: format!(
            "pelvis_drop={:.1}mm knee_flex={:.1}deg foot_pen={:.2}mm hand_err={:.2}mm torso_clearance={:+.1}mm eff_sep={:.3}m clamped={} pole_flip={}",
            probe.pelvis_drop_mm,
            probe.knee_flex_deg,
            probe.foot_penetration_mm,
            probe.hand_error_mm,
            probe.torso_clearance_mm,
            probe.effective_separation_m,
            probe.hyperextension_clamped,
            probe.pole_flip_detected
        ),
        hint: None,
    });

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_sim(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("sim");
    let seed: u64 = flag_value(args, "--seed")
        .and_then(|s| s.parse().ok())
        .unwrap_or(42);
    let ticks: u64 = flag_value(args, "--ticks")
        .and_then(|s| s.parse().ok())
        .unwrap_or(180);
    let packs_dir_arg = flag_value(args, "--packs-dir");
    let pack_arg = flag_value(args, "--pack").unwrap_or("templates/sample-anim-pack/manifest.toml");
    let out_trace = flag_value(args, "--out-trace");
    let out_save = flag_value(args, "--out-save");

    let (packs, source_path_str) = if let Some(dir_arg) = packs_dir_arg {
        let dir_path = PathBuf::from(dir_arg);
        match load_packs_from_dir(&dir_path) {
            Ok(loaded) => (loaded.packs, dir_path.display().to_string()),
            Err(issues) => {
                for issue in issues {
                    report.push(Diagnostic {
                        code: issue.code.into(),
                        severity: Severity::Error,
                        path: issue.path.or_else(|| Some(dir_path.display().to_string())),
                        field: issue.pack_id,
                        message: issue.message,
                        hint: issue.hint,
                    });
                }
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
    } else {
        let mut pack_path = PathBuf::from(pack_arg);
        if pack_path.is_dir() {
            pack_path.push("manifest.toml");
        }
        let path_str = pack_path.display().to_string();
        match fs::read_to_string(&pack_path)
            .map_err(|e| e.to_string())
            .and_then(|s| parse_manifest_toml(&s).map_err(|e| e.to_string()))
        {
            Ok(m) => (vec![m], path_str),
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0401".into(),
                    severity: Severity::Error,
                    path: Some(path_str),
                    field: None,
                    message: format!("failed to load pack for simulation: {e}"),
                    hint: Some(
                        "Pass `--pack templates/sample-anim-pack/manifest.toml` or `--packs-dir templates`."
                            .into(),
                    ),
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
    };

    let mut bridge = MockBridge::default();
    bridge.enable_trace_recording();

    let initiator = bridge.spawn_actor(
        seed.wrapping_mul(10) + 1,
        TransformPod::IDENTITY,
        SkeletonMetrics::preset_6ft5(),
        true,
    );
    let target = bridge.spawn_actor(
        seed.wrapping_mul(10) + 2,
        TransformPod {
            position: [0.0, 0.55, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        SkeletonMetrics::preset_5ft0(),
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&packs, &mut init_cmds);
    let mut runner = SceneRunner::default();
    let mut sim = ActorSim::new(64);
    sim.set_custom_meter(
        seed.wrapping_mul(10) + 2,
        "needs:composure",
        CustomMeterState {
            value: 0.9,
            decay_per_sec: 0.05,
            min: 0.0,
            max: 1.0,
        },
    );

    let Some((scene_pack_id, first_scene)) = packs
        .iter()
        .find_map(|p| p.scenes.first().map(|s| (p.pack.id.as_str(), s)))
    else {
        report.push(Diagnostic {
            code: "E0203".into(),
            severity: Severity::Error,
            path: Some(source_path_str),
            field: Some("scenes".into()),
            message: "pack defines no scenes".into(),
            hint: Some("Add at least one `[[scenes]]` entry.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };
    let scene_full_id = format!("{scene_pack_id}:{}", first_scene.id);
    let scene_hash = hash_canonical_str(&scene_full_id);
    let mut active_scene_id = None;
    let mut snap = WorldSnapshot::with_capacity(8, 32, 4, 4);
    let mut abort_count = 0u32;

    for tick in 1..=ticks {
        bridge.capture_snapshot(tick, &mut snap);
        let mut tick_cmds = Vec::new();
        if tick == 1 {
            tick_cmds.append(&mut init_cmds);
        }

        // Run 1Hz ActorSim every 60 ticks (and tick 1 to seed handle->seed table).
        if tick == 1 || tick % 60 == 0 {
            let active_actors = if active_scene_id.is_some() {
                vec![initiator, target]
            } else {
                vec![]
            };
            let proposals = sim.tick_1hz(
                &snap,
                &active_actors,
                Some(hash_canonical_str("combat_assault")),
                &mut tick_cmds,
            );
            for p in proposals {
                if let SimProposal::EmergencyAbortActor { .. } = p {
                    if let Some(sid) = active_scene_id.take() {
                        runner.abort_scene(&mut manager, sid, &mut tick_cmds);
                        abort_count += 1;
                    }
                }
            }
        }

        // Start sample scene on tick 5.
        if tick == 5 {
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), initiator);
            roles.insert("target".into(), target);
            active_scene_id = runner.start_scene(&mut manager, scene_hash, roles, None, &mut tick_cmds);
        }

        // Simulate live hot-reload swap mid-scene at tick 45.
        if tick == 45 {
            manager.swap_packs(&packs, &mut tick_cmds);
        }

        // Advance active scene runner synchronously on main tick.
        runner.tick(&mut manager, &snap, &sim, &mut tick_cmds);

        // Cleanly abort looping pin_hold near end of simulation to verify state restoration.
        if tick == ticks.saturating_sub(2) {
            if let Some(sid) = active_scene_id.take() {
                runner.abort_scene(&mut manager, sid, &mut tick_cmds);
                sim.record_outcome(target, initiator, 0.25, -0.20, 0.35);
            }
            manager.swap_packs(&[], &mut tick_cmds);
        }

        let stamped: Vec<StampedCommand> = tick_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: tick,
                command,
            })
            .collect();
        bridge.execute_commands(tick, &stamped);
    }

    if let Some(trace_path) = out_trace {
        match File::create(trace_path)
            .and_then(|f| bridge.trace_recorder().unwrap().write_jsonl(BufWriter::new(f)))
        {
            Ok(()) => report.push(Diagnostic {
                code: "I0401".into(),
                severity: Severity::Info,
                path: Some(trace_path.into()),
                field: None,
                message: format!("wrote {} deterministic simulation frames (seed={seed})", ticks),
                hint: None,
            }),
            Err(e) => report.push(Diagnostic {
                code: "E0004".into(),
                severity: Severity::Error,
                path: Some(trace_path.into()),
                field: None,
                message: format!("failed to write trace: {e}"),
                hint: None,
            }),
        }
    }

    if let Some(save_path) = out_save {
        match save_sidecar_atomic(Path::new(save_path), seed, snap.sim_time_sec, &sim.registry) {
            Ok(env) => report.push(Diagnostic {
                code: "I0402".into(),
                severity: Severity::Info,
                path: Some(save_path.into()),
                field: None,
                message: format!(
                    "saved atomic sidecar ({} profile(s), checksum=0x{:08x})",
                    env.payload.profiles.len(),
                    env.checksum
                ),
                hint: None,
            }),
            Err(e) => report.push(Diagnostic {
                code: "E0402".into(),
                severity: Severity::Error,
                path: Some(save_path.into()),
                field: None,
                message: format!("failed to save sidecar: {e}"),
                hint: None,
            }),
        }
    }

    if bridge.loaded_dict_count() != 0
        || bridge.unclosed_appearance_snapshots() != 0
        || bridge.active_prop_count() != 0
    {
        report.push(Diagnostic {
            code: "E0403".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: format!(
                "resource leak detected: loaded_dicts={}, unclosed_outfits={}, leaked_props={}",
                bridge.loaded_dict_count(),
                bridge.unclosed_appearance_snapshots(),
                bridge.active_prop_count()
            ),
            hint: None,
        });
    }

    report.push(Diagnostic {
        code: "I0400".into(),
        severity: Severity::Info,
        path: None,
        field: None,
        message: format!(
            "sim complete (seed={seed}, ticks={ticks}, profiles={}, emergency_aborts={abort_count}, leaked_dicts={}, unclosed_outfits={}, leaked_props={})",
            sim.registry.len(),
            bridge.loaded_dict_count(),
            bridge.unclosed_appearance_snapshots(),
            bridge.active_prop_count()
        ),
        hint: None,
    });

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_inspect_save(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("inspect-save");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");
    let filter_seed: Option<u64> = flag_value(args, "--actor-seed").and_then(|s| s.parse().ok());

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli inspect-save <file.simstate> [--actor-seed N] [--format human|json]".into(),
            hint: Some("Generate one via `backlot-cli sim --out-save /tmp/slot1.simstate`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    match load_sidecar(Path::new(target)) {
        Ok(env) => {
            report.push(Diagnostic {
                code: "I0500".into(),
                severity: Severity::Info,
                path: Some(target.clone()),
                field: None,
                message: format!(
                    "valid sidecar {} v{} (slot=0x{:x}, sim_sec={:.2}, checksum=0x{:08x}, profiles={})",
                    env.magic,
                    env.schema_version,
                    env.save_slot_hash,
                    env.saved_at_sim_sec,
                    env.checksum,
                    env.payload.profiles.len()
                ),
                hint: None,
            });
            for prof in env
                .payload
                .profiles
                .iter()
                .filter(|p| filter_seed.is_none_or(|s| s == p.actor_seed))
            {
                report.push(Diagnostic {
                    code: "I0501".into(),
                    severity: Severity::Info,
                    path: Some(target.clone()),
                    field: Some(format!("actor_seed={}", prof.actor_seed)),
                    message: format!(
                        "stamina={:.2} comfort={:.2} stress={:.2} custom_meters={} tags={} relationships={}",
                        prof.stamina,
                        prof.comfort,
                        prof.stress,
                        prof.custom_meters.len(),
                        prof.status_tags.len(),
                        prof.relationships.len()
                    ),
                    hint: None,
                });
            }
        }
        Err(e) => {
            report.push(Diagnostic {
                code: "E0501".into(),
                severity: Severity::Error,
                path: Some(target.clone()),
                field: None,
                message: format!("sidecar validation failed: {e}"),
                hint: Some("Restore from the `.simstate.bak` backup if the file was corrupted.".into()),
            });
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_diff(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("diff");
    let positional: Vec<&String> = args
        .iter()
        .filter(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human")
        .collect();

    if positional.len() < 2 {
        report.push(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli diff <baseline.trace.jsonl> <candidate.trace.jsonl> [--format human|json]".into(),
            hint: Some("Generate traces via `backlot-cli sim --out-trace baseline.trace.jsonl`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let read_file = |p: &str| -> std::io::Result<_> {
        let f = File::open(p)?;
        TraceRecorder::read_jsonl(BufReader::new(f))
    };

    let (base, cand) = match (read_file(positional[0]), read_file(positional[1])) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            report.push(Diagnostic {
                code: "E0003".into(),
                severity: Severity::Error,
                path: Some(positional[0].clone()),
                field: None,
                message: format!("failed to read trace file: {e}"),
                hint: Some("Verify both `.trace.jsonl` files exist and are valid JSON Lines.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let diffs = diff_traces(&base, &cand);
    if diffs.is_empty() {
        report.push(Diagnostic {
            code: "I0001".into(),
            severity: Severity::Info,
            path: None,
            field: None,
            message: format!("traces match identically across {} ticks", base.len()),
            hint: None,
        });
    } else {
        for d in diffs {
            report.push(Diagnostic {
                code: "E0101".into(),
                severity: Severity::Error,
                path: None,
                field: Some(format!("tick[{}].{}", d.tick, d.field)),
                message: format!("divergence: baseline={} vs candidate={}", d.baseline, d.candidate),
                hint: Some("Inspect command ordering or RNG seed changes at this tick.".into()),
            });
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_smoke_mock(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("smoke-mock");
    let out_path = flag_value(args, "--out").map(str::to_string);
    let ticks: u64 = flag_value(args, "--ticks")
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);

    let mut bridge = MockBridge::default();
    bridge.enable_trace_recording();
    let short_actor = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_5ft0(), true);
    let tall_actor = bridge.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_6ft5(), false);
    let dict = hash_canonical_str("sample@demo@handshake");
    let mut snap = WorldSnapshot::with_capacity(8, 32, 4, 4);

    for tick in 1..=ticks {
        bridge.capture_snapshot(tick, &mut snap);
        let mut cmds = Vec::new();
        if tick == 1 {
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::RequestAnimDict { dict },
            });
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::SnapshotActorAppearance {
                    actor: short_actor,
                    scene: 1,
                },
            });
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::SetPairwiseNoCollision {
                    a: short_actor,
                    b: tall_actor,
                    suppress: true,
                },
            });
        }
        if tick == ticks {
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::SetPairwiseNoCollision {
                    a: short_actor,
                    b: tall_actor,
                    suppress: false,
                },
            });
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::RestoreActorAppearance {
                    actor: short_actor,
                    scene: 1,
                },
            });
            cmds.push(StampedCommand {
                issued_tick: tick,
                command: SceneCommand::ReleaseAnimDict { dict },
            });
        }
        bridge.execute_commands(tick, &cmds);
    }

    if let Some(path) = &out_path {
        match File::create(path)
            .and_then(|f| bridge.trace_recorder().unwrap().write_jsonl(BufWriter::new(f)))
        {
            Ok(()) => report.push(Diagnostic {
                code: "I0002".into(),
                severity: Severity::Info,
                path: Some(path.clone()),
                field: None,
                message: format!("wrote {} deterministic trace frames", ticks),
                hint: None,
            }),
            Err(e) => report.push(Diagnostic {
                code: "E0004".into(),
                severity: Severity::Error,
                path: Some(path.clone()),
                field: None,
                message: format!("failed to write trace: {e}"),
                hint: None,
            }),
        }
    }

    report.push(Diagnostic {
        code: "I0003".into(),
        severity: Severity::Info,
        path: None,
        field: None,
        message: format!(
            "completed {} ticks (5'0\" hash=0x{:016x}, 6'5\" hash=0x{:016x}, leaked_dicts={}, unclosed_outfits={})",
            ticks,
            SkeletonMetrics::preset_5ft0().hash,
            SkeletonMetrics::preset_6ft5().hash,
            bridge.loaded_dict_count(),
            bridge.unclosed_appearance_snapshots(),
        ),
        hint: None,
    });

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_inspect_clip(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("inspect-clip");
    let mut target: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if matches!(a, "--format" | "--time") {
            i += 2;
            continue;
        }
        if !a.starts_with("--") {
            target = Some(a);
            break;
        }
        i += 1;
    }

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0700".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli inspect-clip <clip.bclip> [--time SEC] [--format human|json]".into(),
            hint: Some("Export demo clips with `python3 tools/blender/backlot_export.py --demo-export /tmp/backlot-demo`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let sample_time: f32 = flag_value(args, "--time")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.0);

    match Bclip::load_from_file(Path::new(target)) {
        Ok(clip) => {
            let h = clip.header;
            let track_names: Vec<String> = clip
                .tracks
                .iter()
                .map(|t| {
                    bone_id_to_name(t.bone_id)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("bone_{}", t.bone_id))
                })
                .collect();
            report.push(Diagnostic {
                code: "I0700".into(),
                severity: Severity::Info,
                path: Some(target.into()),
                field: Some("header".into()),
                message: format!(
                    "BCLP v{} valid (fps={}, frames={}, duration_ms={}, bones={}, markers={}, flags=0x{:04x}, clip_hash=0x{:016x})",
                    h.version,
                    h.fps,
                    h.frame_count,
                    h.duration_ms,
                    h.bone_count,
                    h.marker_count,
                    h.flags.bits(),
                    h.clip_id_hash
                ),
                hint: Some(format!("tracks: {}", track_names.join(", "))),
            });

            let pose = clip.sample(sample_time);
            let root_summary = pose
                .root_motion_delta
                .map(|rm| {
                    format!(
                        "root_delta=[{:.4},{:.4},{:.4}]m yaw={:.2}deg",
                        rm.delta_m[0], rm.delta_m[1], rm.delta_m[2], rm.delta_yaw_deg
                    )
                })
                .unwrap_or_else(|| "root_delta=none".into());
            report.push(Diagnostic {
                code: "I0701".into(),
                severity: Severity::Info,
                path: Some(target.into()),
                field: Some(format!("sample@{:.3}s", pose.time_sec)),
                message: format!(
                    "sampled {} bone override(s) at t={:.3}s (phase={:.3}, {})",
                    pose.bone_poses.len(),
                    pose.time_sec,
                    pose.normalized_phase,
                    root_summary
                ),
                hint: None,
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E0701".into(),
                severity: Severity::Error,
                path: Some(target.into()),
                field: None,
                message: format!("failed to parse bclip: {err}"),
                hint: Some("Verify magic `BCLP`, version 1, and FNV-1a 64-bit trailer checksum.".into()),
            });
        }
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn cmd_inject(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("inject");
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let mut positional = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--format" {
            i += 2;
            continue;
        }
        if a == "--dry-run" {
            i += 1;
            continue;
        }
        if !a.starts_with("--") {
            positional.push(a);
        }
        i += 1;
    }

    if positional.len() < 2 {
        report.push(Diagnostic {
            code: "E0800".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli inject <pid|process_name> <dll_or_asi_path> [--dry-run] [--format human|json]".into(),
            hint: Some("Pass `--dry-run` to validate injection preconditions without touching a process.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let target = positional[0];
    let dll_path = Path::new(positional[1]);
    let target_lower = target.to_ascii_lowercase();
    if ["beservice", "beclient", "easyanticheat", "vgk", "battleye"]
        .iter()
        .any(|&ac| target_lower.contains(ac))
    {
        report.push(Diagnostic {
            code: "E0801".into(),
            severity: Severity::Error,
            path: Some(dll_path.display().to_string()),
            field: Some("target".into()),
            message: format!("refused to inject into protected/anti-cheat process `{target}`"),
            hint: Some("Backlot only supports single-player game processes.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let valid_ext = dll_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("asi"));
    if !valid_ext {
        report.push(Diagnostic {
            code: "E0802".into(),
            severity: Severity::Error,
            path: Some(dll_path.display().to_string()),
            field: Some("dll_path".into()),
            message: "module path must have a `.dll` or `.asi` extension".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    if !dry_run && !dll_path.is_file() {
        report.push(Diagnostic {
            code: "E0803".into(),
            severity: Severity::Error,
            path: Some(dll_path.display().to_string()),
            field: Some("dll_path".into()),
            message: "module file does not exist on disk".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    if dry_run {
        report.push(Diagnostic {
            code: "I0800".into(),
            severity: Severity::Info,
            path: Some(dll_path.display().to_string()),
            field: Some("dry_run".into()),
            message: format!(
                "dry-run validated injection target `{target}` for module `{}`",
                dll_path.display()
            ),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::SUCCESS;
    }

    #[cfg(target_os = "windows")]
    {
        report.push(Diagnostic {
            code: "E0804".into(),
            severity: Severity::Error,
            path: Some(dll_path.display().to_string()),
            field: None,
            message: format!(
                "live Win32 remote-thread injection into `{target}` requires a running single-player target; use proxy loader `backlot_loader.dll` or attach via `LoadLibraryW`"
            ),
            hint: Some("Pass `--dry-run` in CI or drop `backlot_loader.dll` next to the game executable.".into()),
        });
        println!("{}", report.render(format));
        ExitCode::FAILURE
    }
    #[cfg(not(target_os = "windows"))]
    {
        report.push(Diagnostic {
            code: "E0804".into(),
            severity: Severity::Error,
            path: Some(dll_path.display().to_string()),
            field: None,
            message: "live process injection is only supported on Windows targets (use `--dry-run` on macOS/Linux)".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        ExitCode::FAILURE
    }
}

fn copy_if_exists(src: &Path, dst: &Path) -> std::io::Result<bool> {
    if !src.is_file() {
        return Ok(false);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(src, dst)?;
    Ok(true)
}

fn copy_named_binary(
    release_dir: &Path,
    stem: &str,
    windows_target_name: &str,
    dest_dir: &Path,
) -> std::io::Result<usize> {
    let mut copied = 0usize;
    let win_src = release_dir.join(format!("{stem}.dll"));
    if copy_if_exists(&win_src, &dest_dir.join(windows_target_name))? {
        copied += 1;
    }
    for ext in ["asi", "dylib", "so"] {
        for prefix in ["", "lib"] {
            let name = format!("{prefix}{stem}.{ext}");
            if copy_if_exists(&release_dir.join(&name), &dest_dir.join(&name))? {
                copied += 1;
            }
        }
    }
    Ok(copied)
}

const DEFAULT_LOADER_TOML: &str = r#"# Backlot Proxy Loader (version.dll / dinput8.dll)
enabled = true
asi_dirs = [".", "Backlot", "scripts"]
require_single_player_gate = true
log_file = "BacklotLoader.log"
"#;

fn cmd_package(args: &[String], format: OutputFormat) -> ExitCode {
    if let Some(conflict_dir) = flag_value(args, "--check-conflicts") {
        return package_cli::cmd_check_conflicts(Path::new(conflict_dir), format);
    }
    if let Some(pack_dir) = flag_value(args, "--pack") {
        return package_cli::cmd_package_single_mod(Path::new(pack_dir), args, format);
    }
    let mut report = DiagnosticReport::new("package");
    let out_dir = PathBuf::from(flag_value(args, "--out").unwrap_or("dist/backlot-release"));
    let version = flag_value(args, "--version").unwrap_or("0.1.0");
    let repo_root = Path::new(".");
    let release_dir = repo_root.join("target/release");

    if let Err(e) = fs::create_dir_all(&out_dir) {
        report.push(Diagnostic {
            code: "E0900".into(),
            severity: Severity::Error,
            path: Some(out_dir.display().to_string()),
            field: None,
            message: format!("failed to create output directory: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let core_dir = out_dir.join("Backlot-Core");
    let menu_dir = out_dir.join("BacklotMenu-Standalone");
    let showcase_dir = out_dir.join("Backlot-LivingWorld-Showcase");
    let sdk_dir = out_dir.join("Backlot-Creator-SDK");
    let fomod_dir = out_dir.join("Backlot-AllInOne-FOMOD");

    let ops = (|| -> std::io::Result<()> {
        // 1. Backlot-Core
        fs::create_dir_all(core_dir.join("Backlot/packs"))?;
        fs::create_dir_all(core_dir.join("Backlot/plugins"))?;
        fs::write(core_dir.join("Backlot/packs/.gitkeep"), b"")?;
        fs::write(core_dir.join("Backlot/plugins/.gitkeep"), b"")?;
        fs::write(core_dir.join("BacklotLoader.toml"), DEFAULT_LOADER_TOML)?;
        fs::write(
            core_dir.join("README.txt"),
            format!("Backlot Core Runtime v{version}\nExtract into <GAME_ROOT>/ (GTA VI or RDR2 RAGE 8 testbed).\n"),
        )?;
        let _ = copy_named_binary(&release_dir, "backlot_asi", "Backlot.asi", &core_dir.join("Backlot"))?;
        let _ = copy_named_binary(
            &release_dir,
            "backlot_core",
            "BacklotCore.dll",
            &core_dir.join("Backlot"),
        )?;
        let _ = copy_named_binary(&release_dir, "backlot_loader", "version.dll", &core_dir)?;

        // 2. BacklotMenu-Standalone
        fs::create_dir_all(menu_dir.join("include"))?;
        let _ = copy_if_exists(
            &repo_root.join("include/backlot_menu.h"),
            &menu_dir.join("include/backlot_menu.h"),
        )?;
        let _ = copy_named_binary(
            &release_dir,
            "backlot_menu_asi",
            "BacklotMenu.asi",
            &menu_dir.join("Backlot"),
        )?;
        fs::write(
            menu_dir.join("README.txt"),
            format!("BacklotMenu Standalone v{version}\nDrop Backlot/BacklotMenu.asi into <GAME_ROOT>/.\n"),
        )?;

        // 3. Backlot-LivingWorld-Showcase
        fs::create_dir_all(showcase_dir.join("Backlot/packs/backlot.living-world"))?;
        fs::create_dir_all(showcase_dir.join("Backlot/plugins/living-world"))?;
        let _ = copy_if_exists(
            &repo_root.join("showcase/living-world/packs/backlot.living-world/manifest.toml"),
            &showcase_dir.join("Backlot/packs/backlot.living-world/manifest.toml"),
        )?;
        let _ = copy_if_exists(
            &repo_root.join("showcase/living-world/plugins/living-world/plugin.toml"),
            &showcase_dir.join("Backlot/plugins/living-world/plugin.toml"),
        )?;
        let _ = copy_if_exists(
            &repo_root.join("showcase/living-world/plugins/living-world/plugin.lua"),
            &showcase_dir.join("Backlot/plugins/living-world/plugin.lua"),
        )?;
        fs::write(
            showcase_dir.join("README.txt"),
            format!("Backlot Living World Showcase v{version}\nRequires Backlot Core.\n"),
        )?;

        // 4. Backlot-Creator-SDK
        fs::create_dir_all(sdk_dir.join("include"))?;
        fs::create_dir_all(sdk_dir.join("schemas"))?;
        fs::create_dir_all(sdk_dir.join("types"))?;
        fs::create_dir_all(sdk_dir.join("tools/blender"))?;
        fs::create_dir_all(sdk_dir.join("docs"))?;
        for rel in [
            "include/plugin_sdk.h",
            "include/backlot_sdk.hpp",
            "include/backlot_menu.h",
            "include/README.md",
            "schemas/manifest.schema.json",
            "schemas/body_profile.schema.json",
            "schemas/plugin.schema.json",
            "schemas/menu.schema.json",
            "types/backlot.lua",
            "tools/blender/backlot_export.py",
            "tools/blender/create_starter_rig.py",
            "docs/llms.txt",
            "docs/llms-full.txt",
        ] {
            let _ = copy_if_exists(&repo_root.join(rel), &sdk_dir.join(rel))?;
        }
        fs::write(
            sdk_dir.join("README.txt"),
            format!(
                "Backlot Creator SDK v{version}\nIncludes C/C++17 headers (`plugin_sdk.h`, `backlot_sdk.hpp`, `backlot_menu.h`), JSON schemas (`manifest`, `plugin`, `menu`), LuaLS stubs (`types/backlot.lua`), Blender tools (`backlot_export.py`, `create_starter_rig.py`), and LLM reference docs (`docs/llms.txt`, `docs/llms-full.txt`).\n"
            ),
        )?;

        // 5. Backlot-AllInOne-FOMOD
        fs::create_dir_all(fomod_dir.join("fomod"))?;
        fs::write(
            fomod_dir.join("fomod/info.xml"),
            format!(
                "<fomod>\n  <Name>Backlot Modding Platform</Name>\n  <Author>Backlot Framework</Author>\n  <Version>{version}</Version>\n  <Description>Modular single-player modding platform for GTA VI (primary RAGE 9 target) and RDR2 (RAGE 8 pre-launch testbed).</Description>\n</fomod>\n"
            ),
        )?;
        fs::write(
            fomod_dir.join("fomod/ModuleConfig.xml"),
            r#"<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="http://qconsulting.ca/fo3/ModConfig5.0.xsd">
  <moduleName>Backlot Modding Platform</moduleName>
  <installSteps order="Explicit">
    <installStep name="Components">
      <optionalFileGroups order="Explicit">
        <group name="Runtime Selection" type="SelectAtLeastOne">
          <plugins order="Explicit">
            <plugin name="Backlot Core Platform (Recommended)">
              <description>Full Backlot runtime (scenes, IK, NPC memory, plugins, and menu) in Backlot/Backlot.asi.</description>
              <files><folder source="00-Core" destination="" priority="0"/></files>
              <typeDescriptor><type name="Recommended"/></typeDescriptor>
            </plugin>
            <plugin name="BacklotMenu Standalone Only">
              <description>Lightweight Pause Menu / settings drawer library without the full Backlot runtime.</description>
              <files><folder source="01-MenuStandalone" destination="" priority="1"/></files>
              <typeDescriptor><type name="Optional"/></typeDescriptor>
            </plugin>
          </plugins>
        </group>
        <group name="ASI Proxy Loader" type="SelectAtMostOne">
          <plugins order="Explicit">
            <plugin name="Install Backlot Proxy Loader (version.dll)">
              <description>Installs BacklotLoader (version.dll + BacklotLoader.toml) with single-player anti-cheat gate. Recommended if you do not already have an ASI loader.</description>
              <files><folder source="03-ProxyLoader" destination="" priority="1"/></files>
              <typeDescriptor><type name="Recommended"/></typeDescriptor>
            </plugin>
            <plugin name="Skip Proxy Loader (Use Existing ASI Loader)">
              <description>Choose this if you already use ScriptHook or another version.dll/dinput8.dll ASI loader.</description>
              <files/>
              <typeDescriptor><type name="Optional"/></typeDescriptor>
            </plugin>
          </plugins>
        </group>
        <group name="Optional Modules" type="SelectAny">
          <plugins order="Explicit">
            <plugin name="Flagship Living World Showcase">
              <description>Region rumors, WorldChronicle, L2/radial encounters, and Pause Menu chronicle tab.</description>
              <files><folder source="02-LivingWorld" destination="" priority="2"/></files>
              <typeDescriptor><type name="Recommended"/></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>
"#,
        )?;
        fs::create_dir_all(fomod_dir.join("00-Core/Backlot/packs"))?;
        fs::create_dir_all(fomod_dir.join("00-Core/Backlot/plugins"))?;
        fs::write(fomod_dir.join("00-Core/Backlot/packs/.gitkeep"), b"")?;
        fs::write(fomod_dir.join("00-Core/Backlot/plugins/.gitkeep"), b"")?;
        let _ = copy_named_binary(&release_dir, "backlot_asi", "Backlot.asi", &fomod_dir.join("00-Core/Backlot"))?;
        let _ = copy_named_binary(
            &release_dir,
            "backlot_core",
            "BacklotCore.dll",
            &fomod_dir.join("00-Core/Backlot"),
        )?;
        fs::create_dir_all(fomod_dir.join("01-MenuStandalone/Backlot"))?;
        let _ = copy_named_binary(
            &release_dir,
            "backlot_menu_asi",
            "BacklotMenu.asi",
            &fomod_dir.join("01-MenuStandalone/Backlot"),
        )?;
        fs::create_dir_all(fomod_dir.join("03-ProxyLoader"))?;
        fs::write(fomod_dir.join("03-ProxyLoader/BacklotLoader.toml"), DEFAULT_LOADER_TOML)?;
        let _ = copy_named_binary(
            &release_dir,
            "backlot_loader",
            "version.dll",
            &fomod_dir.join("03-ProxyLoader"),
        )?;
        fs::create_dir_all(fomod_dir.join("02-LivingWorld/Backlot/packs/backlot.living-world"))?;
        fs::create_dir_all(fomod_dir.join("02-LivingWorld/Backlot/plugins/living-world"))?;
        let _ = copy_if_exists(
            &showcase_dir.join("Backlot/packs/backlot.living-world/manifest.toml"),
            &fomod_dir.join("02-LivingWorld/Backlot/packs/backlot.living-world/manifest.toml"),
        )?;
        let _ = copy_if_exists(
            &showcase_dir.join("Backlot/plugins/living-world/plugin.toml"),
            &fomod_dir.join("02-LivingWorld/Backlot/plugins/living-world/plugin.toml"),
        )?;
        let _ = copy_if_exists(
            &showcase_dir.join("Backlot/plugins/living-world/plugin.lua"),
            &fomod_dir.join("02-LivingWorld/Backlot/plugins/living-world/plugin.lua"),
        )?;

        let manifest = serde_json::json!({
            "schema_version": 1,
            "version": version,
            "bundles": [
                "Backlot-Core",
                "BacklotMenu-Standalone",
                "Backlot-LivingWorld-Showcase",
                "Backlot-Creator-SDK",
                "Backlot-AllInOne-FOMOD"
            ]
        });
        fs::write(
            out_dir.join("RELEASE_MANIFEST.json"),
            serde_json::to_vec_pretty(&manifest).unwrap_or_default(),
        )?;
        Ok(())
    })();

    match ops {
        Ok(()) => report.push(Diagnostic {
            code: "I0900".into(),
            severity: Severity::Info,
            path: Some(out_dir.display().to_string()),
            field: None,
            message: format!(
                "staged 5 modular release packages (v{version}) at {}",
                out_dir.display()
            ),
            hint: Some(
                "Zip each subfolder for Nexus Mods / GitHub Releases (Main: Backlot-AllInOne-FOMOD; Optional: BacklotMenu-Standalone, Backlot-LivingWorld-Showcase, Backlot-Creator-SDK).".into(),
            ),
        }),
        Err(e) => report.push(Diagnostic {
            code: "E0901".into(),
            severity: Severity::Error,
            path: Some(out_dir.display().to_string()),
            field: None,
            message: format!("failed to stage release packages: {e}"),
            hint: None,
        }),
    }

    println!("{}", report.render(format));
    if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

#[derive(Clone, Copy, ValueEnum)]
enum FormatArg {
    Human,
    Json,
}

impl From<FormatArg> for OutputFormat {
    fn from(v: FormatArg) -> Self {
        match v {
            FormatArg::Human => OutputFormat::Human,
            FormatArg::Json => OutputFormat::Json,
        }
    }
}

#[derive(Parser)]
#[command(
    name = "backlot-cli",
    version,
    about = "Backlot creator SDK, validator, live studio, and runtime diagnostics CLI",
    long_about = None
)]
struct Cli {
    /// Output format across subcommands (`human` or `json`).
    #[arg(long, global = true, value_enum)]
    format: Option<FormatArg>,

    /// Disable ANSI color sequences in human diagnostic output.
    #[arg(long, global = true)]
    no_color: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Scaffold a new mod, animation pack, or C-ABI/Lua plugin project.
    New {
        /// Choose `lua-plugin`, `cpp-plugin`, `rust-plugin`, `anim-pack`, `pair`, `reach`, or `override-pack`.
        template: String,
        /// Project / mod identifier or slug (e.g. `demo-lua` or `acme.cool-mod`).
        name: String,
        /// Parent output directory (defaults to current working directory).
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Overwrite files inside an existing non-empty target folder.
        #[arg(long)]
        force: bool,
    },
    /// Watch a pack or plugin directory, auto-linting edits and pushing hot-reload via IPC.
    Watch {
        /// Path to pack directory, `manifest.toml`, plugin directory, or `.lua` script.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Studio IPC port (`127.0.0.1:<port>`).
        #[arg(long, default_value_t = backlot_bridge::DEFAULT_STUDIO_IPC_PORT)]
        port: u16,
        /// Polling interval in milliseconds.
        #[arg(long, default_value_t = 400)]
        interval_ms: u64,
        /// Run a single validation pass and exit cleanly (ideal for CI).
        #[arg(long)]
        once: bool,
    },
    /// Stream structured runtime logs over live IPC or tail offline `backlot.log` & `BacklotLoader.log`.
    Logs {
        #[arg(long, default_value = ".")]
        game_root: PathBuf,
        #[arg(long)]
        data_root: Option<PathBuf>,
        #[arg(long)]
        port: Option<u16>,
        /// Minimum log level (`DEBUG`, `INFO`, `WARN`, `ERROR`, `ALL`).
        #[arg(long)]
        level: Option<String>,
        #[arg(long, default_value_t = 50)]
        lines: usize,
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        offline: bool,
    },
    /// Execute and profile a plugin offline inside an in-memory `RuntimeHost<MockBridge>`.
    SimPlugin {
        /// Path to a `.lua` file or plugin folder containing `plugin.toml`.
        target: PathBuf,
        #[arg(long, default_value_t = 60)]
        ticks: u64,
    },
    /// Manage crash-loop Safe Mode and O(log N) mod bisection sessions.
    SafeMode {
        /// Action: `status`, `on`, `off`, `bisect-start`, `bisect-good`, `bisect-bad`, `bisect-reset`.
        action: String,
        #[arg(long, default_value = ".")]
        game_root: PathBuf,
        #[arg(long)]
        data_root: Option<PathBuf>,
    },
    /// Uninstall an installed pack or plugin from `<game_root>/Backlot/`.
    Uninstall {
        mod_id: String,
        #[arg(long, default_value = ".")]
        game_root: PathBuf,
    },
    /// Validate and autofix (`--fix`) pack manifests, standalone `body_profile.toml` files, or multi-pack folders.
    Lint {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Inspect installation health, logs, crash dumps, and emit redacted support ZIP bundles (`--bundle`).
    Doctor {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Sample a shared prop trajectory and all contact targets without starting a scene.
    SamplePropTrack {
        path: PathBuf,
        #[arg(long)]
        tick: u32,
    },
    /// Audit contact geometry, motion expectations and body-matrix coverage.
    #[command(after_help = "Example:
  backlot-cli audit hello --expect hello/expectations.toml --review review.html --matrix full --fps 60

--expect checks local rotation, planted drift and contact gaps on a single shared-origin pair.
--review saves a self-contained offline HTML replay of the evaluated poses.
--glb take.glb --glb-pair 5 saves every solved sample for one ordered matrix pair.
Choose one non-looping shared_origin scene, a new .glb path and a one-based pair number.
Use --out-report <report.json> for measurements, or --render-sheet <dir> for static views.
Add --metrics-only to omit keyframes from the JSON report. Incompatible with --contact-trace.
Use --contact-trace with --out-report to include contact_trace.entry_stages for shared_origin
scenes, with signed forearm and hand gaps to partner pelvis, belly and chest in millimetres.
--entry-ablation off|advance|uniform disables entry blending, advances the clip during alignment,
or removes the upper-body half-life override. These diagnostic runs always exit unsuccessfully.
Scenes without shared_origin ignore the switch and emit a warning.")]
    Audit {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Launch the offline-first Live Studio web UI.
    Studio {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Probe two-actor IK reach and ground/socket clearance.
    IkProbe {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Simulate pack scene timelines offline through `SceneRunner` & `MockBridge`.
    Sim {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Inspect a `.simstate` cosave envelope and checksum.
    InspectSave {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Inspect `.bclip` frame/marker/root-motion metadata.
    InspectClip {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Bake local XYZ rotation keys into an existing non-looping T-pose clip.
    KeyClip {
        input: PathBuf,
        /// Schema v1 TOML with `[[rotation]]` keys spanning the whole clip.
        #[arg(long)]
        keys: PathBuf,
        /// Destination clip. In-place edits keep a .bak sibling.
        #[arg(long, short = 'o')]
        out: PathBuf,
    },
    /// Re-fit a `.bclip` whose frames are straight-line blends of fewer keys (for example 30 fps motion doubled to 60 fps) so velocity is continuous through each key.
    #[command(
        after_help = "Usage:
  backlot-cli smooth-clip <clip.bclip> --out <clip.bclip> [--key-stride <n>] [--format human|json]

The key spacing is detected from the clip when `--key-stride` is omitted. `--out` may name the input; the previous file is kept as a backup."
    )]
    SmoothClip {
        /// Input `.bclip` file.
        input: PathBuf,
        /// Output `.bclip` file path (may be the input path).
        #[arg(long, short = 'o')]
        out: PathBuf,
        /// Treat every n-th frame as a key instead of detecting the spacing.
        #[arg(long)]
        key_stride: Option<usize>,
    },
    /// Inject (or dry-run verify) `Backlot.asi` into a running process.
    Inject {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Stage modular Nexus Mods / FOMOD release archives.
    Package {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Verify HMAC signatures & SHA-256 checksums and install a mod from `store/mods.toml`.
    Install {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Verify mock smoke scenario execution.
    SmokeMock {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Diff deterministic `TraceRecorder` logs.
    Diff {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Check host/plugin C-ABI v0.11 struct compatibility.
    AbiCheck {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run strict C-ABI / Lua sandbox conformance checks against a plugin.
    Conformance {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run the corridor & soft-tissue penetration physics verification suite.
    #[command(
        after_help = "Usage:\n  backlot-cli physics-test [--export-blender-traces <DIR>] [--validate-body-profile <PATH>] [--format human|json]\n\nFlags:\n  --export-blender-traces <DIR>    Export deterministic 90-frame @ 30 fps mouth & pelvis corridor traces for Blender QA\n  --validate-body-profile <PATH>   Validate a generated body_profile.toml and all referenced .bsdf local SDF files"
    )]
    PhysicsTest {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Inspect or validate a binary AddressLib (`.blal`) database.
    Addresslib {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Auto-generate signature candidates against a PE image.
    AutoSig {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Dump structural anchors from a binary PE image.
    DumpAnchors {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Query live plugin hook profiling metrics over IPC.
    Profile {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Probe, trace, hot-reload, or invoke natives on a live running Backlot session over IPC.
    Live {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Disassemble a native handler or RVA from an offline PE dump (RDR2 / GTA VI).
    #[command(
        after_help = "Usage:\n  backlot-cli disasm-pe <pe_image.bin> [--native <NAME|0xHASH> | --rva <0xRVA> | --verify-cr-skeleton | --verify-cr-frame] [--insns 60] [--follow-calls]\n\nFlags:\n  --native <NAME|0xHASH>   Disassemble a native handler by name or hash\n  --rva <0xRVA>            Disassemble starting at an arbitrary PE RVA\n  --insns <N>              Maximum instructions to decode (default: 60)\n  --follow-calls           Also disassemble direct CALL targets\n  --verify-cr-skeleton     Verify crSkeleton Stage-2 hook symbols uniquely\n  --verify-cr-frame        Verify crFrame Stage-1 DOF hook symbols uniquely"
    )]
    DisasmPe {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Collect or evaluate live geometric and visual QA reports against Epic #17 gates.
    #[command(
        after_help = "Usage:\n  backlot-cli qa evaluate-live-report <report.json> [--scenario tonic-care] [--strict] [--format human|json]\n  backlot-cli qa collect-tonic-care <plan.json> --game-build <version> --out <new-report.json> [--port 7879] [--timeout-ms 30000] [--format human|json]"
    )]
    Qa {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Calibrate a `.obj` character mesh or JSON skeleton/bounds dump into a lint-clean `body_profile.toml`.
    CalibrateMesh {
        /// Input Wavefront `.obj` mesh or JSON skeleton/bounds file.
        input: PathBuf,
        /// Dot-namespaced body profile ID (e.g. `acme.athletic-v1`).
        #[arg(long)]
        body_id: Option<String>,
        /// Human-readable display name for the body profile.
        #[arg(long)]
        name: Option<String>,
        /// SemVer 2.0.0 version string for `[body].version`.
        #[arg(long, default_value = "1.0.0")]
        version: String,
        /// Override up-axis detection (`auto`, `y`, or `z`).
        #[arg(long, default_value = "auto")]
        up_axis: String,
        /// Explicit unit-to-meter multiplier (e.g. `0.01` for cm, `1.0` for meters).
        #[arg(long)]
        scale: Option<f32>,
        /// Output path for generated `body_profile.toml` (prints to stdout when omitted).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Diagnose contact timing and possible support from synchronized absolute clips.
    MotionEvents {
        /// One take in the align-motion manifest format with optional event settings.
        input: PathBuf,
        /// Diagnose limb reach and compare full-take and active contact errors.
        #[arg(long)]
        reach: bool,
        /// Enforce the full-take peak gap tolerance in millimeters.
        #[arg(long, requires = "reach")]
        max_error_mm: Option<f32>,
    },
    /// Plan support-constrained offsets and reachable hand targets for synchronized clips.
    AlignMotion {
        /// JSON with actors, support limits and weighted contact anchors.
        input: PathBuf,
        /// Exit with failure if any remaining gap error exceeds this many millimeters.
        #[arg(long)]
        max_error_mm: Option<f32>,
    },
    /// Convert a `.bvh` or SMPL/video-pose `.json` capture onto `rage9_biped_v1` `.bclip` with contact detection, foot-skate elimination, ROM limits, and Interaction-Mesh synthesis.
    ImportMotion {
        #[command(flatten)]
        mapping: import_motion_cli::MappingArgs,
        /// Input motion capture file (`.bvh` or `.json`).
        input: PathBuf,
        /// Output binary `.bclip` file path.
        #[arg(long, short = 'o')]
        out: PathBuf,
        /// Canonical clip identifier stored in `.bclip` header (defaults to output file stem).
        #[arg(long)]
        clip_id: Option<String>,
        /// Target sample rate in Hz (`1..=240`, defaults to source FPS).
        #[arg(long)]
        fps: Option<u16>,
        /// Explicit unit-to-meter multiplier (auto-detects m/cm/mm when omitted).
        #[arg(long)]
        scale: Option<f32>,
        /// Source up axis (`y` or `z`).
        #[arg(long, default_value = "y")]
        up_axis: String,
        /// Mark the exported `.bclip` as looping.
        #[arg(long)]
        looping: bool,
        /// Disable planted foot-skate elimination.
        #[arg(long)]
        no_skate_fix: bool,
        /// Disable physiological ROM angle clamping.
        #[arg(long)]
        no_rom_clamp: bool,
        /// Optional output path to scaffold a `lint_manifest`-clean `manifest.toml`.
        #[arg(long)]
        emit_manifest: Option<PathBuf>,
        /// Optional existing `manifest.toml` to lint and fast-audit alongside the imported `.bclip`.
        #[arg(long)]
        validate_manifest: Option<PathBuf>,
        /// Optional `rig_calibration.json` exported from live game to verify bone/socket/landmark coverage.
        #[arg(long)]
        rig_calibration: Option<PathBuf>,
        /// Pack ID used when `--emit-manifest` is supplied.
        #[arg(long, default_value = "backlot.imported")]
        pack_id: String,
    },
}

fn resolve_cli_format(cli_format: Option<FormatArg>, args: &[String]) -> OutputFormat {
    cli_format.map(Into::into).unwrap_or_else(|| parse_format(args))
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    set_no_color(cli.no_color);

    match cli.command {
        Some(Commands::New {
            template,
            name,
            dir,
            force,
        }) => scaffold::cmd_new(
            &template,
            &name,
            dir.as_deref(),
            force,
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::Watch {
            path,
            port,
            interval_ms,
            once,
        }) => devtools_cli::cmd_watch(
            &path,
            port,
            interval_ms,
            once,
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::Logs {
            game_root,
            data_root,
            port,
            level,
            lines,
            follow,
            offline,
        }) => devtools_cli::cmd_logs(
            &game_root,
            data_root.as_deref(),
            port,
            level.as_deref(),
            lines,
            follow,
            offline,
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::SimPlugin { target, ticks }) => {
            devtools_cli::cmd_sim_plugin(&target, ticks, resolve_cli_format(cli.format, &[]))
        }
        Some(Commands::SafeMode {
            action,
            game_root,
            data_root,
        }) => devtools_cli::cmd_safe_mode(
            &action,
            &game_root,
            data_root.as_deref(),
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::Uninstall { mod_id, game_root }) => {
            store::cmd_uninstall(&mod_id, &game_root, resolve_cli_format(cli.format, &[]))
        }
        Some(Commands::Lint { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_lint(&args, fmt)
        }
        Some(Commands::Doctor { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_doctor(&args, fmt)
        }
        Some(Commands::SamplePropTrack { path, tick }) => {
            let result = std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| serde_json::from_slice::<backlot_stage::prop_tracks::PropTrack>(&bytes)
                    .map_err(|e| e.to_string()))
                .and_then(|track| track.sample(tick));
            match result {
                Ok(sample) => {
                    println!("{}", serde_json::to_string_pretty(&sample).expect("valid sample"));
                    ExitCode::SUCCESS
                }
                Err(message) => {
                    eprintln!("Invalid prop track or tick: {message}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(Commands::Audit { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            audit_cli::cmd_audit(&args, fmt)
        }
        Some(Commands::Studio { args }) => studio::cmd_studio(&args),
        Some(Commands::Live { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            live_cli::cmd_live(&args, fmt)
        }
        Some(Commands::DisasmPe { args }) => live_cli::cmd_disasm_pe(&args),
        Some(Commands::Qa { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            qa_cli::cmd_qa(&args, fmt)
        }
        Some(Commands::CalibrateMesh {
            input,
            body_id,
            name,
            version,
            up_axis,
            scale,
            out,
        }) => calibrate_cli::cmd_calibrate_mesh(
            &input,
            body_id.as_deref(),
            name.as_deref(),
            &version,
            &up_axis,
            scale,
            out.as_deref(),
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::IkProbe { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_ik_probe(&args, fmt)
        }
        Some(Commands::Sim { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_sim(&args, fmt)
        }
        Some(Commands::InspectSave { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_inspect_save(&args, fmt)
        }
        Some(Commands::InspectClip { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_inspect_clip(&args, fmt)
        }
        Some(Commands::KeyClip { input, keys, out }) => {
            key_clip_cli::run(&input, &keys, &out, resolve_cli_format(cli.format, &[]))
        }
        Some(Commands::SmoothClip {
            input,
            out,
            key_stride,
        }) => smooth_clip_cli::cmd_smooth_clip(
            &smooth_clip_cli::SmoothClipArgs {
                input,
                out,
                key_stride,
            },
            resolve_cli_format(cli.format, &[]),
        ),
        Some(Commands::Inject { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_inject(&args, fmt)
        }
        Some(Commands::Package { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_package(&args, fmt)
        }
        Some(Commands::Install { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            store::cmd_install(&args, fmt)
        }
        Some(Commands::SmokeMock { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_smoke_mock(&args, fmt)
        }
        Some(Commands::Diff { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_diff(&args, fmt)
        }
        Some(Commands::AbiCheck { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            conformance::cmd_abi_check(&args, fmt)
        }
        Some(Commands::Conformance { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            conformance::cmd_conformance(&args, fmt)
        }
        Some(Commands::PhysicsTest { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            physics_test_cli::cmd_physics_test(&args, fmt)
        }
        Some(Commands::Addresslib { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_addresslib(&args, fmt)
        }
        Some(Commands::AutoSig { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_auto_sig(&args, fmt)
        }
        Some(Commands::DumpAnchors { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_dump_anchors(&args, fmt)
        }
        Some(Commands::Profile { args }) => {
            let fmt = resolve_cli_format(cli.format, &args);
            cmd_profile(&args, fmt)
        }
        Some(Commands::MotionEvents { input, reach, max_error_mm }) => {
            motion_events_cli::run(&input, reach, max_error_mm, resolve_cli_format(cli.format, &[]))
        }
        Some(Commands::AlignMotion { input, max_error_mm }) => {
            align_motion_cli::run(&input, max_error_mm, resolve_cli_format(cli.format, &[]))
        }
        Some(Commands::ImportMotion {
            mapping,
            input,
            out,
            clip_id,
            fps,
            scale,
            up_axis,
            looping,
            no_skate_fix,
            no_rom_clamp,
            emit_manifest,
            validate_manifest,
            rig_calibration,
            pack_id,
        }) => import_motion_cli::cmd_import_motion(
            &import_motion_cli::ImportMotionArgs {
                mapping,
                input,
                out,
                clip_id,
                fps,
                scale,
                up_axis,
                looping,
                no_skate_fix,
                no_rom_clamp,
                emit_manifest,
                validate_manifest,
                rig_calibration,
                pack_id,
            },
            resolve_cli_format(cli.format, &[]),
        ),
        None => {
            if matches!(cli.format, Some(FormatArg::Json)) {
                let mut report = DiagnosticReport::new("help");
                report.push(Diagnostic {
                    code: "I0000".into(),
                    severity: Severity::Info,
                    path: None,
                    field: None,
                    message: "subcommands: new, watch, logs, sim-plugin, safe-mode, studio, audit, doctor, lint, calibrate-mesh, import-motion, ik-probe, sim, inspect-save, inspect-clip, smooth-clip, inject, package, install, uninstall, smoke-mock, diff, abi-check, conformance, physics-test, addresslib, auto-sig, dump-anchors, profile, live, disasm-pe".into(),
                    hint: Some("Run `backlot-cli --help` or `backlot-cli new --help` to get started.".into()),
                });
                println!("{}", report.render(OutputFormat::Json));
            } else {
                let _ = Cli::command().print_help();
                println!();
            }
            ExitCode::SUCCESS
        }
    }
}

fn cmd_addresslib(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("addresslib");
    let Some(target) = args.iter().find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human") else {
        report.push(Diagnostic {
            code: "E0701".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli addresslib <file.bin|file.json> [--format human|json]".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };
    let bytes = match fs::read(target) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0702".into(),
                severity: Severity::Error,
                path: Some(target.clone()),
                field: None,
                message: format!("failed to read file: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    if let Ok(lib) = backlot_scan::AddressLib::from_bytes(&bytes) {
        report.push(Diagnostic {
            code: "I0700".into(),
            severity: Severity::Info,
            path: Some(target.clone()),
            field: None,
            message: format!(
                "AddressLib valid: game={} build={} module={} entries={}",
                lib.header.game_id, lib.header.build_version, lib.header.module_name, lib.len()
            ),
            hint: None,
        });
    } else if let Ok(cm) = backlot_scan::NativeCrossmap::from_bytes(&bytes) {
        report.push(Diagnostic {
            code: "I0701".into(),
            severity: Severity::Info,
            path: Some(target.clone()),
            field: None,
            message: format!(
                "NativeCrossmap valid: game={} build={} entries={}",
                cm.game_id, cm.build_version, cm.len()
            ),
            hint: None,
        });
    } else if let Ok(lib) = serde_json::from_slice::<backlot_scan::AddressLib>(&bytes) {
        report.push(Diagnostic {
            code: "I0702".into(),
            severity: Severity::Info,
            path: Some(target.clone()),
            field: None,
            message: format!(
                "AddressLib JSON valid: game={} build={} entries={}",
                lib.header.game_id, lib.header.build_version, lib.len()
            ),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E0703".into(),
            severity: Severity::Error,
            path: Some(target.clone()),
            field: None,
            message: "unrecognized or corrupted AddressLib/NativeCrossmap file".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }
    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

fn cmd_profile(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("profile");
    let port: u16 = flag_value(args, "--port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(backlot_bridge::DEFAULT_STUDIO_IPC_PORT);
    match backlot_runtime::send_ipc_request(
        port,
        &backlot_bridge::StudioIpcRequest::GetProfilerStats,
        std::time::Duration::from_secs(1),
    ) {
        Ok(backlot_bridge::StudioIpcResponse::ProfilerStats { entries }) => {
            for e in entries {
                let err_suffix = e
                    .last_error
                    .as_deref()
                    .map(|s| format!(" last_error={s}"))
                    .unwrap_or_default();
                report.push(Diagnostic {
                    code: "I0800".into(),
                    severity: Severity::Info,
                    path: None,
                    field: Some(e.plugin_id.clone()),
                    message: format!(
                        "{}: calls={} ema={:.2}us avg={:.2}us max={}us errors={}{err_suffix}",
                        e.plugin_id, e.call_count, e.ema_us, e.avg_us, e.max_us, e.error_count
                    ),
                    hint: e.last_error,
                });
            }
            println!("{}", report.render(format));
            ExitCode::SUCCESS
        }
        Ok(_) => ExitCode::FAILURE,
        Err(err) => {
            report.push(Diagnostic {
                code: "E0801".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: format!("failed to query Studio IPC on 127.0.0.1:{port}: {err}"),
                hint: Some("Start a live Backlot session before querying profiler stats.".into()),
            });
            println!("{}", report.render(format));
            ExitCode::FAILURE
        }
    }
}

fn read_tail_lines(path: &Path, max_lines: usize) -> Option<Vec<String>> {
    let raw = fs::read_to_string(path).ok()?;
    let lines: Vec<String> = raw.lines().map(ToString::to_string).collect();
    let start = lines.len().saturating_sub(max_lines);
    Some(lines[start..].to_vec())
}

#[derive(Debug, serde::Serialize)]
struct DoctorSnapshot {
    game_root: String,
    data_root: String,
    present_files: Vec<String>,
    missing_files: Vec<String>,
    pack_count: usize,
    plugin_count: usize,
    loader_log_tail: Option<Vec<String>>,
    runtime_log_tail: Option<Vec<String>>,
    latest_crash_path: Option<String>,
    latest_crash_excerpt: Option<String>,
    boot_selftest_path: Option<String>,
    boot_selftest: Option<backlot_bridge::ipc::LiveBootSelfTestSummary>,
    boot_selftest_error: Option<String>,
}

fn collect_doctor_snapshot(
    game_root: &Path,
    data_root_override: Option<PathBuf>,
    tail_lines: usize,
) -> DoctorSnapshot {
    let paths = backlot_bridge::BacklotPaths::resolve(game_root, data_root_override);
    let checks = [
        ("version.dll", paths.game_root.join("version.dll")),
        ("dinput8.dll", paths.game_root.join("dinput8.dll")),
        (
            "BacklotLoader.toml",
            paths.game_root.join("BacklotLoader.toml"),
        ),
        (
            "Backlot/Backlot.asi",
            paths.backlot_root.join("Backlot.asi"),
        ),
        (
            "Backlot/BacklotCore.dll",
            paths.backlot_root.join("BacklotCore.dll"),
        ),
        (
            "Backlot/BacklotMenu.asi",
            paths.backlot_root.join("BacklotMenu.asi"),
        ),
        (
            "Backlot/addresslib.blal",
            paths.backlot_root.join("addresslib.blal"),
        ),
        (
            "Backlot/addresslib.json",
            paths.backlot_root.join("addresslib.json"),
        ),
        (
            "Backlot/crossmap.blcm",
            paths.backlot_root.join("crossmap.blcm"),
        ),
        (
            "Backlot/crossmap.txt",
            paths.backlot_root.join("crossmap.txt"),
        ),
    ];
    let mut present_files = Vec::new();
    let mut missing_files = Vec::new();
    for (label, p) in checks {
        if p.is_file() {
            present_files.push(label.to_string());
        } else {
            missing_files.push(label.to_string());
        }
    }

    let pack_count = fs::read_dir(&paths.packs_dir)
        .ok()
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().join("manifest.toml").is_file())
                .count()
        })
        .unwrap_or(0);
    let plugin_count = fs::read_dir(&paths.plugins_dir)
        .ok()
        .map(|rd| {
            rd.flatten()
                .filter(|e| {
                    let p = e.path();
                    p.is_dir() || p.extension().is_some_and(|x| x == "lua" || x == "dll")
                })
                .count()
        })
        .unwrap_or(0);

    let loader_log_tail = read_tail_lines(&paths.game_root.join("BacklotLoader.log"), tail_lines);
    let runtime_log_tail = read_tail_lines(&paths.logs_dir.join("backlot.log"), tail_lines);

    let mut crash_candidates: Vec<PathBuf> = Vec::new();
    let panic_crash = paths.logs_dir.join("BacklotCrash.json");
    if panic_crash.is_file() {
        crash_candidates.push(panic_crash);
    }
    if let Ok(rd) = fs::read_dir(&paths.logs_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with("crash_") && name.ends_with(".json") && p.is_file() {
                crash_candidates.push(p);
            }
        }
    }
    crash_candidates.sort();
    let latest_crash_path = crash_candidates.last().map(|p| p.display().to_string());
    let latest_crash_excerpt = crash_candidates.last().and_then(|p| {
        fs::read_to_string(p).ok().map(|s| {
            let max = 4096.min(s.len());
            s[..max].to_string()
        })
    });

    let selftest_file = paths.logs_dir.join("boot_selftest.json");
    let mut boot_selftest_path = None;
    let mut boot_selftest = None;
    let mut boot_selftest_error = None;
    if selftest_file.is_file() {
        boot_selftest_path = Some(selftest_file.display().to_string());
        match fs::read_to_string(&selftest_file) {
            Ok(raw) => {
                if let Ok(rep) = serde_json::from_str::<backlot_runtime::BootSelfTestReport>(&raw) {
                    boot_selftest = Some(rep.to_ipc_summary());
                } else {
                    match serde_json::from_str::<backlot_bridge::ipc::LiveBootSelfTestSummary>(&raw)
                    {
                        Ok(summary) => boot_selftest = Some(summary),
                        Err(e) => boot_selftest_error = Some(e.to_string()),
                    }
                }
            }
            Err(e) => boot_selftest_error = Some(e.to_string()),
        }
    }

    DoctorSnapshot {
        game_root: paths.game_root.display().to_string(),
        data_root: paths.data_root.display().to_string(),
        present_files,
        missing_files,
        pack_count,
        plugin_count,
        loader_log_tail,
        runtime_log_tail,
        latest_crash_path,
        latest_crash_excerpt,
        boot_selftest_path,
        boot_selftest,
        boot_selftest_error,
    }
}

fn build_doctor_bundle(
    bundle_path: &Path,
    game_root: &Path,
    data_root_override: Option<PathBuf>,
    report: &DiagnosticReport,
) -> Result<usize, String> {
    let paths = backlot_bridge::BacklotPaths::resolve(game_root, data_root_override);
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
    let rep_json = devtools_cli::redact_user_paths(&report.render_with_color(OutputFormat::Json, false));
    entries.push(("doctor_report.json".to_string(), rep_json.into_bytes()));

    let mut add_redacted_file = |zip_name: &str, disk_path: &Path| {
        if let Ok(bytes) = fs::read(disk_path) {
            let max_bytes = bytes.len().min(2 * 1024 * 1024);
            let slice = &bytes[..max_bytes];
            if let Ok(text) = std::str::from_utf8(slice) {
                let clean = devtools_cli::redact_user_paths(text);
                entries.push((zip_name.to_string(), clean.into_bytes()));
            } else {
                entries.push((zip_name.to_string(), slice.to_vec()));
            }
        }
    };

    for (zip_name, p) in [
        ("BacklotLoader.log", paths.game_root.join("BacklotLoader.log")),
        ("logs/backlot.log", paths.logs_dir.join("backlot.log")),
        ("logs/boot_selftest.json", paths.logs_dir.join("boot_selftest.json")),
        ("logs/crash_summary.txt", paths.logs_dir.join("crash_summary.txt")),
        ("logs/BacklotCrash.json", paths.logs_dir.join("BacklotCrash.json")),
        ("user/safe_mode.toml", paths.user_dir.join("safe_mode.toml")),
        ("user/overrides.toml", paths.user_dir.join("overrides.toml")),
    ] {
        if p.is_file() {
            add_redacted_file(zip_name, &p);
        }
    }

    let mut crashes: Vec<PathBuf> = fs::read_dir(&paths.logs_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("crash_") && n.ends_with(".json"))
        })
        .collect();
    crashes.sort();
    if let Some(latest) = crashes.last() {
        let name = latest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("crash_latest.json");
        add_redacted_file(&format!("logs/{name}"), latest);
    }

    let refs: Vec<(&str, Vec<u8>)> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.clone()))
        .collect();
    devtools_cli::write_zip_archive(bundle_path, &refs).map_err(|e| e.to_string())?;
    Ok(entries.len())
}

fn doctor_install_hint(files: &[String]) -> Option<String> {
    let has = |name: &str| files.iter().any(|file| file == name);
    if !has("Backlot/Backlot.asi") {
        return Some("Check --game-root points to the game folder containing Backlot/Backlot.asi. If the file is missing, reinstall the Backlot release there.".into());
    }
    if !has("Backlot/BacklotCore.dll") {
        return Some("Backlot/BacklotCore.dll is missing. Close the game and restore the matching DLL beside Backlot.asi from the same Backlot release.".into());
    }
    if !has("version.dll") && !has("dinput8.dll") {
        return Some("No version.dll or dinput8.dll found in the game folder. Check your ASI loader setup if Backlot fails to start.".into());
    }
    None
}

fn run_doctor_report(args: &[String]) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("doctor");
    let game_root = PathBuf::from(flag_value(args, "--game-root").unwrap_or("."));
    let data_root_override = flag_value(args, "--data-root").map(PathBuf::from);
    let port: u16 = flag_value(args, "--port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(backlot_bridge::DEFAULT_STUDIO_IPC_PORT);
    let tail_lines: usize = flag_value(args, "--lines")
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    let strict = args.iter().any(|a| a == "--strict");
    let bundle_path = flag_value(args, "--bundle").map(PathBuf::from);

    let snap = collect_doctor_snapshot(&game_root, data_root_override.clone(), tail_lines);
    let live_ipc = studio::handle_live_status_api(port);

    let asi_present = snap.present_files.iter().any(|f| f == "Backlot/Backlot.asi");
    report.push(Diagnostic {
        code: if strict && !asi_present { "E0950" } else { "I0950" }.into(),
        severity: if strict && !asi_present {
            Severity::Error
        } else {
            Severity::Info
        },
        path: Some(snap.game_root.clone()),
        field: Some("install".into()),
        message: format!(
            "present=[{}] packs={} plugins={} data_root={}",
            snap.present_files.join(", "),
            snap.pack_count,
            snap.plugin_count,
            snap.data_root
        ),
        hint: doctor_install_hint(&snap.present_files),
    });

    report.push(Diagnostic {
        code: "I0951".into(),
        severity: Severity::Info,
        path: None,
        field: Some("ipc".into()),
        message: if let Some(st) = &live_ipc.status {
            format!(
                "connected=true port={} target={} tick={} active_scenes={} packs={} plugins={} attached={} core_generation={}",
                live_ipc.port, st.game_build, st.tick, st.active_scenes, st.loaded_packs,
                st.loaded_plugins, st.attached, st.core_generation
            )
        } else {
            format!("connected=false port={} (session state unknown)", live_ipc.port)
        },
        hint: live_ipc.status.is_none().then(|| {
            "No runtime reply. This is expected with the game closed. If Story Mode is running, check the IPC port and BacklotLoader.log.".into()
        }),
    });

    if let Some(lines) = &snap.loader_log_tail {
        report.push(Diagnostic {
            code: "I0952".into(),
            severity: Severity::Info,
            path: Some(format!("{}/BacklotLoader.log", snap.game_root)),
            field: Some("loader_log".into()),
            message: lines.join("\n"),
            hint: None,
        });
    }
    if let Some(lines) = &snap.runtime_log_tail {
        report.push(Diagnostic {
            code: "I0953".into(),
            severity: Severity::Info,
            path: Some(format!("{}/logs/backlot.log", snap.data_root)),
            field: Some("runtime_log".into()),
            message: lines.join("\n"),
            hint: None,
        });
    }
    if let (Some(cpath), Some(excerpt)) = (&snap.latest_crash_path, &snap.latest_crash_excerpt) {
        report.push(Diagnostic {
            code: "W0954".into(),
            severity: if strict {
                Severity::Error
            } else {
                Severity::Warning
            },
            path: Some(cpath.clone()),
            field: Some("crash_report".into()),
            message: excerpt.clone(),
            hint: Some("Share this crash report along with loader_log and runtime_log.".into()),
        });
    }
    if let Some(st) = &snap.boot_selftest {
        let details = if st.details.is_empty() {
            String::new()
        } else {
            format!(" details=[{}]", st.details.join("; "))
        };
        report.push(Diagnostic {
            code: if st.passed { "I0955" } else { "E0955" }.into(),
            severity: if st.passed {
                Severity::Info
            } else {
                Severity::Error
            },
            path: snap.boot_selftest_path.clone(),
            field: Some("boot_selftest".into()),
            message: format!(
                "passed={} total_checks={} failed_checks={}{}",
                st.passed, st.total_checks, st.failed_checks, details
            ),
            hint: if !st.passed {
                Some("Inspect failed boot self-test checks in logs/boot_selftest.json.".into())
            } else {
                None
            },
        });
    } else if let Some(err) = &snap.boot_selftest_error {
        report.push(Diagnostic {
            code: "E0955".into(),
            severity: Severity::Error,
            path: snap.boot_selftest_path.clone(),
            field: Some("boot_selftest".into()),
            message: format!("failed to parse boot_selftest.json: {err}"),
            hint: Some("Check that logs/boot_selftest.json is valid UTF-8 JSON.".into()),
        });
    }

    if let Some(bundle_out) = bundle_path {
        match build_doctor_bundle(&bundle_out, &game_root, data_root_override, &report) {
            Ok(entry_count) => report.push(Diagnostic {
                code: "I0956".into(),
                severity: Severity::Info,
                path: Some(bundle_out.display().to_string()),
                field: Some("bundle".into()),
                message: format!("wrote redacted diagnostic bundle ({entry_count} files)"),
                hint: Some("Safe to attach this ZIP archive to bug reports.".into()),
            }),
            Err(err) => report.push(Diagnostic {
                code: "E0956".into(),
                severity: Severity::Error,
                path: Some(bundle_out.display().to_string()),
                field: Some("bundle".into()),
                message: format!("failed to create diagnostic bundle: {err}"),
                hint: None,
            }),
        }
    }

    report
}

fn cmd_doctor(args: &[String], format: OutputFormat) -> ExitCode {
    let report = run_doctor_report(args);
    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod doctor_tests {
    use super::*;

    #[test]
    fn lint_autofix_repairs_common_manifest_issues_and_creates_backup() {
        let dir = std::env::temp_dir().join(format!("backlot_lint_fix_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join("manifest.toml");
        // Missing `schema_version = 1`, missing `[pack].version`, uppercase/spaces in `id`, CRLF endings.
        fs::write(
            &manifest_path,
            "[pack]\r\nid = \"Acme.Cool Pack\"   \r\nname = \"Cool\"\r\nmin_framework_version = \"0.1.0\"\r\n\r\n[[overrides]]\r\nid = \"ovr1\"\r\ntarget_scene = \"acme.grappling-core:cqc_wall_pin\"\r\ntarget_node = \"approach_grab\"\r\npriority = 50\r\n",
        )
        .unwrap();

        let code = cmd_lint(
            &[manifest_path.display().to_string(), "--fix".into()],
            OutputFormat::Json,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        let updated = fs::read_to_string(&manifest_path).unwrap();
        assert!(updated.contains("schema_version = 1"));
        assert!(updated.contains("id = \"acme.cool-pack\""));
        assert!(updated.contains("version = \"0.1.0\""));
        assert!(dir.join("manifest.toml.bak").is_file());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_distinguishes_incomplete_installs_from_alternative_loaders() {
        let mut files = vec![];
        assert!(doctor_install_hint(&files).unwrap().contains("--game-root"));
        files.push("Backlot/Backlot.asi".into());
        assert!(doctor_install_hint(&files).unwrap().contains("BacklotCore.dll"));
        files.push("Backlot/BacklotCore.dll".into());
        assert!(doctor_install_hint(&files).unwrap().contains("ASI loader"));
        for loader in ["version.dll", "dinput8.dll"] {
            files.push(loader.into());
            assert_eq!(doctor_install_hint(&files), None);
            files.pop();
        }
    }

    #[test]
    fn doctor_bundle_creates_redacted_zip_and_returns_failure_on_failed_selftest() {
        let dir = std::env::temp_dir().join(format!("backlot_doctor_bundle_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let data = dir.join("data");
        let zip_out = dir.join("support.zip");
        fs::create_dir_all(game.join("Backlot")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(game.join("Backlot/Backlot.asi"), b"asi").unwrap();
        fs::write(
            data.join("logs/backlot.log"),
            "{\"level\":\"ERROR\",\"msg\":\"C:\\\\Users\\\\SecretUser\\\\Backlot failed\"}\n",
        )
        .unwrap();
        fs::write(
            data.join("logs/boot_selftest.json"),
            r#"{"passed":false,"total_checks":4,"failed_checks":1,"details":["addresslib_pe_match:FAIL"]}"#,
        )
        .unwrap();

        let args = vec![
            "--game-root".into(),
            game.display().to_string(),
            "--data-root".into(),
            data.display().to_string(),
            "--bundle".into(),
            zip_out.display().to_string(),
        ];
        let report = run_doctor_report(&args);
        assert!(!report.ok, "failed boot_selftest must fail doctor");
        assert_eq!(cmd_doctor(&args, OutputFormat::Json), ExitCode::FAILURE);

        let zip_bytes = fs::read(&zip_out).unwrap();
        assert_eq!(&zip_bytes[0..4], b"PK\x03\x04");
        let zip_str = String::from_utf8_lossy(&zip_bytes);
        assert!(!zip_str.contains("SecretUser"), "username must be redacted");
        assert!(zip_str.contains("<USER>"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn doctor_collects_files_logs_and_crash_summary() {
        let dir = std::env::temp_dir().join(format!("backlot_doctor_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let game = dir.join("game");
        let data = dir.join("data");
        fs::create_dir_all(game.join("Backlot/packs/demo")).unwrap();
        fs::create_dir_all(data.join("logs")).unwrap();
        fs::write(game.join("Backlot/Backlot.asi"), b"asi").unwrap();
        fs::write(game.join("Backlot/packs/demo/manifest.toml"), b"schema_version = 1\n").unwrap();
        fs::write(game.join("BacklotLoader.log"), "[1] [INFO] loaded Backlot.asi\n").unwrap();
        fs::write(data.join("logs/backlot.log"), "{\"msg\":\"ok\"}\n").unwrap();
        fs::write(data.join("logs/crash_123.json"), "{\"exception_code\":0}").unwrap();
        fs::write(
            data.join("logs/boot_selftest.json"),
            r#"{"passed":true,"total_checks":4,"failed_checks":0,"details":["corridor:ok"]}"#,
        )
        .unwrap();

        let snap = collect_doctor_snapshot(&game, Some(data.clone()), 10);
        assert!(snap.present_files.iter().any(|f| f == "Backlot/Backlot.asi"));
        assert!(snap.missing_files.iter().any(|f| f == "Backlot/BacklotCore.dll"));
        fs::write(game.join("Backlot/BacklotCore.dll"), b"core").unwrap();
        let updated = collect_doctor_snapshot(&game, Some(data.clone()), 10);
        assert!(updated.present_files.iter().any(|f| f == "Backlot/BacklotCore.dll"));
        assert_eq!(snap.pack_count, 1);
        assert_eq!(
            snap.loader_log_tail.as_ref().unwrap()[0],
            "[1] [INFO] loaded Backlot.asi"
        );
        assert_eq!(snap.runtime_log_tail.as_ref().unwrap()[0], "{\"msg\":\"ok\"}");
        assert!(snap
            .latest_crash_path
            .as_deref()
            .unwrap()
            .ends_with("crash_123.json"));
        let st = snap.boot_selftest.as_ref().expect("boot_selftest summary");
        assert!(st.passed);
        assert_eq!(st.total_checks, 4);
        assert_eq!(st.failed_checks, 0);
        assert!(snap
            .boot_selftest_path
            .as_deref()
            .unwrap()
            .ends_with("boot_selftest.json"));

        let _ = fs::remove_dir_all(&dir);
    }
}

fn positional_args(args: &[String], value_flags: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        if value_flags.contains(&args[i].as_str()) {
            i += 2;
        } else if args[i].starts_with("--") {
            i += 1;
        } else {
            out.push(args[i].clone());
            i += 1;
        }
    }
    out
}

fn parse_hex_u64(raw: &str) -> Result<u64, std::num::ParseIntError> {
    let trimmed = raw
        .trim()
        .strip_prefix("0x")
        .or_else(|| raw.trim().strip_prefix("0X"))
        .unwrap_or(raw.trim());
    u64::from_str_radix(trimmed, 16)
}

fn parse_pe_auto_layout(bytes: &[u8], force_file_layout: bool) -> Result<(backlot_scan::PeImageView<'_>, bool), backlot_scan::ScanError> {
    let is_mapped = !force_file_layout;
    let pe = backlot_scan::PeImageView::parse(bytes, is_mapped)?;
    if is_mapped
        && pe
            .sections
            .iter()
            .filter(|s| s.is_executable())
            .all(|s| pe.section_slice(s).is_none())
    {
        if let Ok(unmapped) = backlot_scan::PeImageView::parse(bytes, false) {
            return Ok((unmapped, false));
        }
    }
    Ok((pe, is_mapped))
}

fn run_auto_sig_report(args: &[String]) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("auto-sig");
    let pos = positional_args(
        args,
        &["--symbol", "--max-bytes", "--out-blal", "--format"],
    );
    if pos.len() < 2 {
        report.push(Diagnostic {
            code: "E0751".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli auto-sig <pe_dump> <rva_hex> [--symbol <name>] [--max-bytes 64] [--file] [--out-blal <path>] [--format human|json]".into(),
            hint: Some("Pass a memory-mapped or on-disk PE32+ image and target RVA (e.g. 0x1029).".into()),
        });
        return report;
    }

    let pe_path = Path::new(&pos[0]);
    let target_rva = match parse_hex_u64(&pos[1]).ok().and_then(|v| u32::try_from(v).ok()) {
        Some(v) => v,
        None => {
            report.push(Diagnostic {
                code: "E0752".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: Some("rva".into()),
                message: format!("invalid 32-bit hex RVA `{}`", pos[1]),
                hint: Some("Use a 32-bit hex offset such as `0x123450`.".into()),
            });
            return report;
        }
    };

    let bytes = match fs::read(pe_path) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0753".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to read PE image: {e}"),
                hint: None,
            });
            return report;
        }
    };

    let force_file = args.iter().any(|a| a == "--file");
    let (pe, is_mapped) = match parse_pe_auto_layout(&bytes, force_file) {
        Ok(v) => v,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0754".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("invalid PE32+ image: {e}"),
                hint: None,
            });
            return report;
        }
    };

    let symbol = flag_value(args, "--symbol").unwrap_or("discovered_symbol");
    let max_bytes = flag_value(args, "--max-bytes")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(64);

    let sig = match backlot_scan::synthesize_unique_signature(&pe, target_rva, symbol, max_bytes) {
        Ok(s) => s,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0755".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: Some(symbol.into()),
                message: format!("signature synthesis failed at RVA 0x{target_rva:x}: {e}"),
                hint: Some("Try increasing `--max-bytes` (up to 128) or targeting a unique caller.".into()),
            });
            return report;
        }
    };

    if let Some(out_blal) = flag_value(args, "--out-blal") {
        let out_path = Path::new(out_blal);
        let module_name = pe_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("target.exe")
            .to_string();
        let mut lib = backlot_scan::AddressLib::new(backlot_scan::AddressLibHeader {
            game_id: "discovered".into(),
            build_version: format!("ts_{:08x}", pe.time_date_stamp),
            pe_timestamp: pe.time_date_stamp,
            module_name,
        });
        lib.insert(
            hash_canonical_str(symbol),
            target_rva as u64,
            Some(symbol.to_string()),
        );
        let payload = if out_path.extension().and_then(|e| e.to_str()) == Some("json") {
            serde_json::to_vec_pretty(&lib).unwrap_or_default()
        } else {
            lib.to_bytes()
        };
        if let Err(e) = backlot_bridge::write_file_atomic(out_path, &payload) {
            report.push(Diagnostic {
                code: "E0756".into(),
                severity: Severity::Error,
                path: Some(out_path.display().to_string()),
                field: None,
                message: format!("failed to write AddressLib output: {e}"),
                hint: None,
            });
            return report;
        }
    }

    report.push(Diagnostic {
        code: "I0750".into(),
        severity: Severity::Info,
        path: Some(pe_path.display().to_string()),
        field: Some(symbol.into()),
        message: format!(
            "rva=0x{:x} pattern=\"{}\" bytes={} insns={} wildcards={} layout={}",
            sig.target_rva,
            sig.ida_pattern,
            sig.byte_len,
            sig.insn_count,
            sig.wildcard_count,
            if is_mapped { "mapped" } else { "file" }
        ),
        hint: Some(sig.rust_snippet),
    });
    report
}

fn cmd_auto_sig(args: &[String], format: OutputFormat) -> ExitCode {
    let report = run_auto_sig_report(args);
    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn run_dump_anchors_report(args: &[String]) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("dump-anchors");
    let pos = positional_args(
        args,
        &["--base", "--domains", "--max-xrefs", "--out", "--format"],
    );
    let Some(pe_arg) = pos.first() else {
        report.push(Diagnostic {
            code: "E0761".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli dump-anchors <pe_dump> [--base <hex>] [--domains all|ui,animation,events,...] [--max-xrefs 32] [--file] [--out <anchors.json>] [--format human|json]".into(),
            hint: None,
        });
        return report;
    };

    let domains = match flag_value(args, "--domains") {
        None | Some("all") => backlot_scan::DiscoveryDomain::ALL.to_vec(),
        Some(csv) => {
            let mut list = Vec::new();
            for item in csv.split(',').filter(|s| !s.trim().is_empty()) {
                match backlot_scan::DiscoveryDomain::from_str_lossy(item) {
                    Some(d) => list.push(d),
                    None => {
                        report.push(Diagnostic {
                            code: "E0762".into(),
                            severity: Severity::Error,
                            path: None,
                            field: Some("domains".into()),
                            message: format!("unknown discovery domain `{item}`"),
                            hint: Some("Valid domains: script_vm, ui, animation, events, entities, camera, audio, input, physics_cloth, appearance_wanted.".into()),
                        });
                        return report;
                    }
                }
            }
            if list.is_empty() {
                backlot_scan::DiscoveryDomain::ALL.to_vec()
            } else {
                list
            }
        }
    };

    let pe_path = Path::new(pe_arg);
    let bytes = match fs::read(pe_path) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0763".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to read PE dump: {e}"),
                hint: None,
            });
            return report;
        }
    };

    let force_file = args.iter().any(|a| a == "--file");
    let (pe, _) = match parse_pe_auto_layout(&bytes, force_file) {
        Ok(v) => v,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0764".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("invalid PE32+ image: {e}"),
                hint: None,
            });
            return report;
        }
    };

    let actual_base = match flag_value(args, "--base") {
        Some(raw) => match parse_hex_u64(raw) {
            Ok(b) => b,
            Err(_) => {
                report.push(Diagnostic {
                    code: "E0765".into(),
                    severity: Severity::Error,
                    path: Some(pe_path.display().to_string()),
                    field: Some("base".into()),
                    message: format!("invalid hex image base `{raw}`"),
                    hint: None,
                });
                return report;
            }
        },
        None => pe.image_base,
    };

    let max_xrefs = flag_value(args, "--max-xrefs")
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(32);

    let anchors = backlot_scan::scan_pe_anchors(&pe, actual_base, &domains, max_xrefs);

    if let Some(out_file) = flag_value(args, "--out") {
        let out_path = Path::new(out_file);
        let json = serde_json::to_vec_pretty(&anchors).unwrap_or_default();
        if let Err(e) = backlot_bridge::write_file_atomic(out_path, &json) {
            report.push(Diagnostic {
                code: "E0766".into(),
                severity: Severity::Error,
                path: Some(out_path.display().to_string()),
                field: None,
                message: format!("failed to write anchors JSON: {e}"),
                hint: None,
            });
            return report;
        }
        report.push(Diagnostic {
            code: "I0761".into(),
            severity: Severity::Info,
            path: Some(out_path.display().to_string()),
            field: None,
            message: format!(
                "wrote anchor report across {} domain(s) (base=0x{:x}, ts=0x{:08x})",
                anchors.domains.len(),
                actual_base,
                pe.time_date_stamp
            ),
            hint: None,
        });
    }

    for dom in &anchors.domains {
        let xref_count: usize = dom.string_hits.iter().map(|s| s.xrefs.len()).sum();
        let callee_count: usize = dom
            .string_hits
            .iter()
            .map(|s| s.one_hop_callees.len())
            .sum();
        report.push(Diagnostic {
            code: "I0760".into(),
            severity: Severity::Info,
            path: Some(pe_path.display().to_string()),
            field: Some(dom.domain.as_str().into()),
            message: format!(
                "domain={} strings={} xrefs={} one_hop_callees={} rtti_vtables={}",
                dom.domain.as_str(),
                dom.string_hits.len(),
                xref_count,
                callee_count,
                dom.rtti_vtables.len()
            ),
            hint: None,
        });
    }

    report
}

fn cmd_dump_anchors(args: &[String], format: OutputFormat) -> ExitCode {
    let report = run_dump_anchors_report(args);
    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod discovery_cli_tests {
    use super::*;
    use backlot_scan::{IMAGE_SCN_CNT_CODE, IMAGE_SCN_MEM_EXECUTE, IMAGE_SCN_MEM_READ};

    fn make_synthetic_mapped_pe(runtime_base: u64) -> Vec<u8> {
        let mut img = vec![0u8; 0x4000];
        img[0..2].copy_from_slice(b"MZ");
        img[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        img[0x80..0x84].copy_from_slice(b"PE\0\0");
        img[0x84 + 2..0x84 + 4].copy_from_slice(&2u16.to_le_bytes());
        img[0x84 + 4..0x84 + 8].copy_from_slice(&0x5566_7788u32.to_le_bytes());
        img[0x84 + 16..0x84 + 18].copy_from_slice(&0x00F0u16.to_le_bytes());
        let opt = 0x84 + 20;
        img[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        img[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[opt + 24..opt + 32].copy_from_slice(&0x1_4000_0000u64.to_le_bytes());
        img[opt + 0x38..opt + 0x3c].copy_from_slice(&0x4000u32.to_le_bytes());
        img[opt + 0x3c..opt + 0x40].copy_from_slice(&0x400u32.to_le_bytes());

        let sec0 = opt + 0xF0;
        img[sec0..sec0 + 5].copy_from_slice(b".text");
        img[sec0 + 8..sec0 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 12..sec0 + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 16..sec0 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 20..sec0 + 24].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec0 + 36..sec0 + 40].copy_from_slice(
            &(IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE | IMAGE_SCN_MEM_READ).to_le_bytes(),
        );

        let sec1 = sec0 + 40;
        img[sec1..sec1 + 6].copy_from_slice(b".rdata");
        img[sec1 + 8..sec1 + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 12..sec1 + 16].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 16..sec1 + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        img[sec1 + 20..sec1 + 24].copy_from_slice(&0x2000u32.to_le_bytes());
        img[sec1 + 36..sec1 + 40].copy_from_slice(&IMAGE_SCN_MEM_READ.to_le_bytes());

        img[0x2010..0x201C].copy_from_slice(b"DATABINDING\0");
        img[0x1020..0x1029].copy_from_slice(&[0x48, 0x89, 0x5C, 0x24, 0x08, 0x48, 0x83, 0xEC, 0x20]);
        img[0x1029..0x102C].copy_from_slice(&[0x48, 0x8D, 0x0D]);
        img[0x102C..0x1030].copy_from_slice(&0x0FE0i32.to_le_bytes());
        img[0x1030] = 0xE8;
        img[0x1031..0x1035].copy_from_slice(&0x01CBi32.to_le_bytes());
        img[0x1035] = 0xC3;
        img[0x1200] = 0xC3;

        img[0x2110..0x2123].copy_from_slice(b".?AVcrSkeletonData\0");
        img[0x2200..0x2204].copy_from_slice(&1u32.to_le_bytes());
        img[0x220C..0x2210].copy_from_slice(&0x2100u32.to_le_bytes());
        img[0x2214..0x2218].copy_from_slice(&0x2200u32.to_le_bytes());
        img[0x2300..0x2308].copy_from_slice(&(runtime_base + 0x2200).to_le_bytes());
        img[0x2308..0x2310].copy_from_slice(&(runtime_base + 0x1020).to_le_bytes());
        img
    }

    #[test]
    fn cli_auto_sig_and_dump_anchors_roundtrip() {
        let dir = std::env::temp_dir().join(format!("backlot_cli_discovery_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let runtime_base = 0x0000_7FF6_1000_0000u64;
        let pe_path = dir.join("game_dump.bin");
        let blal_path = dir.join("sig.blal");
        let anchors_path = dir.join("anchors.json");
        fs::write(&pe_path, make_synthetic_mapped_pe(runtime_base)).unwrap();

        let sig_report = run_auto_sig_report(&[
            pe_path.display().to_string(),
            "0x1029".into(),
            "--symbol".into(),
            "rage_databinding_mgr".into(),
            "--out-blal".into(),
            blal_path.display().to_string(),
        ]);
        assert!(sig_report.ok, "auto-sig failed: {sig_report:?}");
        assert!(blal_path.is_file());
        let lib = backlot_scan::AddressLib::from_bytes(&fs::read(&blal_path).unwrap()).unwrap();
        assert_eq!(lib.resolve_rva_by_name("rage_databinding_mgr"), Some(0x1029));

        let anchor_report = run_dump_anchors_report(&[
            pe_path.display().to_string(),
            "--base".into(),
            format!("0x{runtime_base:x}"),
            "--domains".into(),
            "ui,animation".into(),
            "--out".into(),
            anchors_path.display().to_string(),
        ]);
        assert!(anchor_report.ok, "dump-anchors failed: {anchor_report:?}");
        let parsed: backlot_scan::AnchorDumpReport =
            serde_json::from_slice(&fs::read(&anchors_path).unwrap()).unwrap();
        assert_eq!(parsed.domains.len(), 2);
        assert!(parsed.domains[0]
            .string_hits
            .iter()
            .any(|s| s.query == "DATABINDING" && s.one_hop_callees.contains(&0x1200)));
        assert_eq!(parsed.domains[1].rtti_vtables.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
