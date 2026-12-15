mod glb;
mod review;

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as FmtWrite,
    fs,
    path::PathBuf,
    process::ExitCode,
};

use backlot_bridge::{BIPED_V1_PARENTS, TransformPod};
use backlot_stage::{
    audit_pack_set, audit_prop_contracts, load_packs_quarantined, ActorRigPose, AuditBudgets,
    AuditConfig, AuditFlagKind, AuditKeyFrame, AuditMatrixMode, AuditPairResult, AuditReport,
    AuditSceneProfile, AuditSceneResult, BclipLibrary, FlaggedTick, OrientedCapsule,
    OrientedEllipsoid, PackManifest, PenetrationSample, RomViolation,
};

use crate::diagnostics::{set_no_color, Diagnostic, DiagnosticReport, OutputFormat, Severity};

/// Parsed configuration options for `backlot-cli audit`.
#[derive(Debug, Clone)]
pub struct AuditCliOptions {
    pub expect: Option<PathBuf>,
    pub target: PathBuf,
    pub scene: Option<String>,
    pub matrix: AuditMatrixMode,
    pub profile: AuditSceneProfile,
    pub review: Option<PathBuf>,
    pub glb: Option<(PathBuf, usize)>,
    pub out_report: Option<PathBuf>,
    pub render_sheet: Option<PathBuf>,
    /// `--stage1-ik`: opt into [`AuditConfig::stage1_ik_layer`].
    pub stage1_ik_layer: bool,
    /// `--canonical-pelvis` opts into the offline canonical pelvis for Stage-1 IK.
    pub canonical_pelvis: bool,
    /// Preview hand clearance on the blended Stage-1 pose offline.
    pub blend_clearance: bool,
    pub contact_trace: bool,
    pub entry_ablation: Option<backlot_stage::contact_diagnostics::EntryAblation>,
    pub metrics_only: bool,
    pub fps: u32,
}

/// Result of running a pack audit programmatically (packs loaded, audit report, and diagnostics).
#[derive(Debug, Clone)]
pub struct AuditExecution {
    pub audit_report: AuditReport,
    pub diagnostics: DiagnosticReport,
    #[cfg_attr(not(test), allow(dead_code))]
    pub exported_sheets: Vec<PathBuf>,
}

const AUDIT_USAGE: &str = "usage: backlot-cli audit <pack_or_dir> [--scene <id>] [--expect <path.toml>] [--matrix fast|full] [--profile auto|standoff|strike|grapple|hug|seated|prone] [--out-report <file.json> [--contact-trace | --metrics-only]] [--entry-ablation off|advance|uniform] [--fps 30|60|120] [--render-sheet <dir>] [--review <file.html>] [--glb <take.glb> --glb-pair <1-based index>] [--stage1-ik [--canonical-pelvis] [--blend-clearance]] [--format human|json]";

fn parse_matrix_mode(raw: &str) -> Option<AuditMatrixMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "fast" => Some(AuditMatrixMode::Fast),
        "full" => Some(AuditMatrixMode::Full),
        _ => None,
    }
}

fn parse_scene_profile(raw: &str) -> Option<AuditSceneProfile> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(AuditSceneProfile::Auto),
        "standoff" => Some(AuditSceneProfile::Standoff),
        "strike" => Some(AuditSceneProfile::Strike),
        "grapple" => Some(AuditSceneProfile::Grapple),
        "hug" => Some(AuditSceneProfile::Hug),
        "seated" => Some(AuditSceneProfile::Seated),
        "prone" => Some(AuditSceneProfile::Prone),
        _ => None,
    }
}

fn parse_audit_args(args: &[String]) -> Result<AuditCliOptions, Box<Diagnostic>> {
    let mut target: Option<PathBuf> = None;
    let mut scene: Option<String> = None;
    let mut matrix = AuditMatrixMode::Fast;
    let mut profile = AuditSceneProfile::Auto;
    let mut review_path = None;
    let mut glb_path = None;
    let mut glb_pair = None;
    let mut out_report: Option<PathBuf> = None;
    let mut render_sheet: Option<PathBuf> = None;
    let mut stage1_ik_layer = false;
    let mut canonical_pelvis = false;
    let mut blend_clearance = false;
    let mut contact_trace = false;
    let mut entry_ablation = None;
    let mut metrics_only = false;
    let mut expect = None;
    let mut fps = None;
    let flag_error = |flag: &str, message: &str| {
        Box::new(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: Some(flag.into()),
            message: message.into(),
            hint: Some(AUDIT_USAGE.into()),
        })
    };

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--help" | "-h" => {
                return Err(Box::new(Diagnostic {
                    code: "E0002".into(),
                    severity: Severity::Error,
                    path: None,
                    field: None,
                    message: AUDIT_USAGE.into(),
                    hint: Some("Try `backlot-cli audit templates/sample-anim-pack --matrix fast`.".into()),
                }));
            }
            // Consumed by `cmd_audit` (the top-level clap flag cannot see it after the subcommand
            // because `audit` captures its trailing arguments verbatim).
            "--no-color" => i += 1,
            // Opt-in: evaluate the Stage-1 `PRE_EXPR_IK` island-solver layer as the live game does.
            "--stage1-ik" => {
                stage1_ik_layer = true;
                i += 1;
            }
            "--canonical-pelvis" | "--blend-clearance" => {
                let enabled = if arg == "--canonical-pelvis" {
                    &mut canonical_pelvis
                } else {
                    &mut blend_clearance
                };
                if *enabled {
                    return Err(flag_error(arg, &format!("duplicate flag `{arg}`")));
                }
                *enabled = true;
                i += 1;
            }
            "--metrics-only" => {
                if metrics_only {
                    return Err(flag_error(arg, "duplicate --metrics-only"));
                }
                metrics_only = true;
                i += 1;
            }
            "--entry-ablation" => {
                use backlot_stage::contact_diagnostics::EntryAblation;
                if entry_ablation.is_some() {
                    return Err(flag_error(arg, "duplicate --entry-ablation"));
                }
                entry_ablation = Some(match args.get(i + 1).map(String::as_str) {
                    Some("off") => EntryAblation::Off,
                    Some("advance") => EntryAblation::Advance,
                    Some("uniform") => EntryAblation::Uniform,
                    _ => return Err(flag_error(arg, "expected off, advance or uniform")),
                });
                i += 2;
            }
            "--contact-trace" => {
                if contact_trace {
                    return Err(flag_error(arg, "duplicate --contact-trace"));
                }
                contact_trace = true;
                i += 1;
            }
            "--expect" | "--fps" | "--scene" | "--matrix" | "--profile" | "--out-report" | "--render-sheet"
            | "--review" | "--glb" | "--glb-pair" | "--format" => {
                let Some(val) = args.get(i + 1) else {
                    return Err(Box::new(Diagnostic {
                        code: "E0002".into(),
                        severity: Severity::Error,
                        path: None,
                        field: Some(arg.into()),
                        message: format!("flag `{arg}` requires a value"),
                        hint: Some(AUDIT_USAGE.into()),
                    }));
                };
                match arg {
                    "--expect" => {
                        if val.starts_with("--") || val.trim().is_empty() || expect.is_some() {
                            return Err(flag_error(arg, "provide one motion expectation TOML path"));
                        }
                        expect = Some(PathBuf::from(val));
                    }
                    "--fps" => {
                        if fps.is_some() || !matches!(val.as_str(), "30" | "60" | "120") {
                            return Err(flag_error(arg, "provide one simulation rate of 30, 60 or 120 Hz"));
                        }
                        fps = val.parse().ok();
                    }
                    "--scene" => scene = Some(val.clone()),
                    "--matrix" => {
                        matrix = parse_matrix_mode(val).ok_or_else(|| {
                            Box::new(Diagnostic {
                                code: "E0002".into(),
                                severity: Severity::Error,
                                path: None,
                                field: Some("--matrix".into()),
                                message: format!("unknown audit matrix mode `{val}`"),
                                hint: Some("Use `--matrix fast` or `--matrix full`.".into()),
                            })
                        })?;
                    }
                    "--profile" => {
                        profile = parse_scene_profile(val).ok_or_else(|| {
                            Box::new(Diagnostic {
                                code: "E0002".into(),
                                severity: Severity::Error,
                                path: None,
                                field: Some("--profile".into()),
                                message: format!("unknown audit profile `{val}`"),
                                hint: Some(
                                    "Use `auto`, `standoff`, `strike`, `grapple`, `hug`, `seated`, or `prone`."
                                        .into(),
                                ),
                            })
                        })?;
                    }
                    "--glb" => {
                        let path = PathBuf::from(val);
                        if glb_path.is_some() || val.starts_with('-')
                            || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
                        {
                            return Err(flag_error(arg, "provide one new output path ending in .glb"));
                        }
                        glb_path = Some(path);
                    }
                    "--glb-pair" => {
                        let number = val.parse::<usize>().ok().filter(|&n| n > 0);
                        if glb_pair.is_some() || number.is_none() || !val.bytes().all(|b| b.is_ascii_digit()) {
                            return Err(flag_error(arg, "provide one positive one-based matrix pair number"));
                        }
                        glb_pair = number;
                    }
                    "--review" => {
                        if review_path.is_some() || val.starts_with('-') || !val.to_ascii_lowercase().ends_with(".html") {
                            return Err(flag_error(arg, "provide one output path ending in .html"));
                        }
                        review_path = Some(PathBuf::from(val));
                    }
                    "--out-report" if val.starts_with("--") || val.trim().is_empty() => {
                        return Err(flag_error(arg, "provide a JSON report path"));
                    }
                    "--out-report" => out_report = Some(PathBuf::from(val)),
                    "--render-sheet" => render_sheet = Some(PathBuf::from(val)),
                    "--format" if val != "human" && val != "json" => {
                        return Err(Box::new(Diagnostic {
                            code: "E0002".into(),
                            severity: Severity::Error,
                            path: None,
                            field: Some("--format".into()),
                            message: format!("unknown output format `{val}`"),
                            hint: Some("Use `--format human` or `--format json`.".into()),
                        }));
                    }
                    _ => {}
                }
                i += 2;
            }
            _ if arg.starts_with("--") => {
                return Err(Box::new(Diagnostic {
                    code: "E0002".into(),
                    severity: Severity::Error,
                    path: None,
                    field: Some(arg.into()),
                    message: format!("unknown flag `{arg}` for `audit`"),
                    hint: Some(AUDIT_USAGE.into()),
                }));
            }
            _ => {
                if target.is_some() {
                    return Err(Box::new(Diagnostic {
                        code: "E0002".into(),
                        severity: Severity::Error,
                        path: None,
                        field: None,
                        message: format!("unexpected positional argument `{arg}`"),
                        hint: Some(AUDIT_USAGE.into()),
                    }));
                }
                target = Some(PathBuf::from(arg));
                i += 1;
            }
        }
    }

    for (flag, enabled) in [
        ("--canonical-pelvis", canonical_pelvis),
        ("--blend-clearance", blend_clearance),
    ] {
        if enabled && !stage1_ik_layer {
            return Err(flag_error(flag, &format!("`{flag}` requires `--stage1-ik`")));
        }
    }

    let Some(target) = target else {
        return Err(Box::new(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: AUDIT_USAGE.into(),
            hint: Some("Try `backlot-cli audit templates/sample-anim-pack --matrix fast`.".into()),
        }));
    };

    if metrics_only && out_report.is_none() {
        return Err(flag_error("--metrics-only", "--metrics-only requires --out-report"));
    }
    if metrics_only && contact_trace {
        return Err(flag_error("--metrics-only", "--metrics-only cannot be combined with --contact-trace"));
    }
    if contact_trace && out_report.is_none() {
        return Err(flag_error("--contact-trace", "contact traces require --out-report"));
    }
    if let Some(path) = &review_path {
        if [Some(&target), expect.as_ref(), out_report.as_ref(), render_sheet.as_ref()].into_iter()
            .flatten().any(|other| review::same_path(path, other)) {
            return Err(flag_error("--review", "review output must differ from the inputs, report and sheet directory"));
        }
    }
    if let (Some(input), Some(output)) = (&expect, &out_report) {
        if review::same_path(input, output) {
            return Err(flag_error("--out-report", "report must not overwrite the motion expectations"));
        }
    }
    let glb = match (glb_path, glb_pair) {
        (Some(path), Some(number)) => {
            let count = backlot_stage::build_matrix_pairs(matrix).len();
            if number > count {
                return Err(flag_error("--glb-pair", &format!("choose a pair from 1 to {count} for this matrix")));
            }
            if [Some(&target), expect.as_ref(), out_report.as_ref(), render_sheet.as_ref(), review_path.as_ref()]
                .into_iter().flatten().any(|other| review::same_path(&path, other))
            {
                return Err(flag_error("--glb", "GLB output must differ from all inputs and other outputs"));
            }
            match fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(flag_error("--glb", &format!("cannot check GLB destination: {e}"))),
                Ok(_) => return Err(flag_error("--glb", "GLB destination already exists. Choose a new path")),
            }
            Some((path, number))
        }
        (None, None) => None,
        _ => return Err(flag_error("--glb", "provide both --glb and --glb-pair")),
    };
    Ok(AuditCliOptions {
        glb,
        review: review_path,
        expect,
        contact_trace,
        entry_ablation,
        metrics_only,
        fps: fps.unwrap_or(60),
        target,
        scene,
        matrix,
        profile,
        out_report,
        render_sheet,
        stage1_ik_layer,
        canonical_pelvis,
        blend_clearance,
    })
}

fn sanitize_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_underscore = false;
    let normalized = raw.replace('\'', "ft").replace('"', "");
    for ch in normalized.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore && !out.is_empty() {
            out.push('_');
            last_underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

fn worst_penetration_sample(
    pair: &AuditPairResult,
    expected: bool,
) -> Option<(&AuditKeyFrame, &PenetrationSample)> {
    pair.keyframes
        .iter()
        .flat_map(|kf| {
            kf.penetrations
                .iter()
                .filter(move |p| p.expected == expected && (!expected || p.allowed_squish_mm.is_finite()))
                .map(move |p| (kf, p))
        })
        .max_by(|a, b| a.1.depth_mm.total_cmp(&b.1.depth_mm))
}

fn find_flagged_tick(pair: &AuditPairResult, kind: AuditFlagKind) -> Option<&FlaggedTick> {
    pair.flagged_ticks.iter().find(|f| f.kind == kind)
}

fn worst_ik_pin_summary(pair: &AuditPairResult, tick: u64) -> Option<(String, String, f32)> {
    pair.keyframes
        .iter()
        .find(|kf| kf.tick == tick)
        .and_then(|kf| {
            kf.poses
                .iter()
                .flat_map(|pose| {
                    pose.ik_pins_applied.iter().map(move |pin| {
                        (pose.role.clone(), format!("{:?}", pin.limb), pin.error_mm)
                    })
                })
                .max_by(|a, b| a.2.total_cmp(&b.2))
        })
}

fn first_pole_flip_summary(pair: &AuditPairResult) -> Option<(u64, String, String, String)> {
    for kf in &pair.keyframes {
        for pose in &kf.poses {
            for pin in &pose.ik_pins_applied {
                if pin.pole_flip_detected {
                    return Some((
                        kf.tick,
                        kf.node_id.clone(),
                        pose.role.clone(),
                        format!("{:?}", pin.limb),
                    ));
                }
            }
        }
    }
    None
}

fn emit_pair_diagnostics(
    scene: &AuditSceneResult,
    pair: &AuditPairResult,
    budgets: &AuditBudgets,
    report: &mut DiagnosticReport,
) {
    let scene_ref = format!("{}:{}", scene.pack_id, scene.scene_id);
    let pair_label = format!("{} -> {}", pair.initiator_build, pair.target_build);
    let field_tag = format!("{scene_ref} [{pair_label}]");
    let mut emitted_error = false;

    if pair.max_unexpected_penetration_mm > budgets.max_unexpected_penetration_mm {
        emitted_error = true;
        let sampled = worst_penetration_sample(pair, false);
        let msg = if let Some((kf, pen)) = sampled
            .filter(|(_, p)| p.depth_mm > budgets.max_unexpected_penetration_mm)
        {
            let proxy_desc = format!(
                "{}.{} \u{2194} {}.{}",
                pen.role_a, pen.part_a, pen.role_b, pen.part_b
            );
            if pair.max_unexpected_penetration_mm > pen.depth_mm + 0.1 {
                format!(
                    "scene `{}` pair `{}` tick {} (node `{}`): unexpected penetration {} = {:.1} mm (peak {:.1} mm, budget {:.1} mm)",
                    scene.scene_id,
                    pair_label,
                    kf.tick,
                    kf.node_id,
                    proxy_desc,
                    pen.depth_mm,
                    pair.max_unexpected_penetration_mm,
                    budgets.max_unexpected_penetration_mm
                )
            } else {
                format!(
                    "scene `{}` pair `{}` tick {} (node `{}`): unexpected penetration {} = {:.1} mm (budget {:.1} mm)",
                    scene.scene_id,
                    pair_label,
                    kf.tick,
                    kf.node_id,
                    proxy_desc,
                    pen.depth_mm,
                    budgets.max_unexpected_penetration_mm
                )
            }
        } else if let Some((kf, pen)) = sampled {
            let proxy_desc = format!(
                "{}.{} \u{2194} {}.{}",
                pen.role_a, pen.part_a, pen.role_b, pen.part_b
            );
            format!(
                "scene `{}` pair `{}`: peak unexpected penetration {:.1} mm (budget {:.1} mm; nearest sampled at tick {} node `{}`: {} = {:.1} mm)",
                scene.scene_id,
                pair_label,
                pair.max_unexpected_penetration_mm,
                budgets.max_unexpected_penetration_mm,
                kf.tick,
                kf.node_id,
                proxy_desc,
                pen.depth_mm
            )
        } else if let Some(ft) = find_flagged_tick(pair, AuditFlagKind::WorstPenetration) {
            format!(
                "scene `{}` pair `{}` tick {} (node `{}`): unexpected penetration {} = {:.1} mm (budget {:.1} mm)",
                scene.scene_id,
                pair_label,
                ft.tick,
                ft.node_id,
                ft.detail.replace("<->", "\u{2194}"),
                pair.max_unexpected_penetration_mm,
                budgets.max_unexpected_penetration_mm
            )
        } else {
            format!(
                "scene `{}` pair `{}`: unexpected penetration actor_a \u{2194} actor_b = {:.1} mm (budget {:.1} mm)",
                scene.scene_id,
                pair_label,
                pair.max_unexpected_penetration_mm,
                budgets.max_unexpected_penetration_mm
            )
        };
        report.push(Diagnostic {
            code: "E1001".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: msg,
            hint: Some(
                "Increase `scenes.approach.capture_radius_m` (or omit it for body-aware auto-spacing), adjust clip posture/spacing, or declare `contact_anchor` / `ik_pins` if this contact is intentional."
                    .into(),
            ),
        });
    }

    if pair.max_expected_contact_squish_mm > budgets.max_expected_contact_squish_mm {
        emitted_error = true;
        let msg = if let Some((kf, pen)) = worst_penetration_sample(pair, true)
            .filter(|(_, p)| p.depth_mm > budgets.max_expected_contact_squish_mm)
        {
            let proxy_desc = format!(
                "{}.{} \u{2194} {}.{}",
                pen.role_a, pen.part_a, pen.role_b, pen.part_b
            );
            format!(
                "scene `{}` pair `{}` tick {} (node `{}`): expected contact squish {} = {:.1} mm exceeds budget {:.1} mm",
                scene.scene_id,
                pair_label,
                kf.tick,
                kf.node_id,
                proxy_desc,
                pen.depth_mm.max(pair.max_expected_contact_squish_mm),
                budgets.max_expected_contact_squish_mm
            )
        } else {
            format!(
                "scene `{}` pair `{}`: expected contact squish {:.1} mm exceeds budget {:.1} mm",
                scene.scene_id,
                pair_label,
                pair.max_expected_contact_squish_mm,
                budgets.max_expected_contact_squish_mm
            )
        };
        report.push(Diagnostic {
            code: "E1001".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: msg,
            hint: Some(
                "Back off `contact_anchor.offset_local` or `ik_pins.offset_local` slightly outward from the target mesh surface."
                    .into(),
            ),
        });
    }

    if pair.max_foot_ground_penetration_mm > budgets.max_foot_ground_penetration_mm {
        emitted_error = true;
        let ctx = find_flagged_tick(pair, AuditFlagKind::WorstGroundPenetration)
            .map(|f| format!("tick {} (node `{}`)", f.tick, f.node_id))
            .unwrap_or_else(|| "simulated ticks".into());
        report.push(Diagnostic {
            code: "E1002".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}` {}: foot/body ground penetration {:.1} mm exceeds budget {:.1} mm",
                scene.scene_id,
                pair_label,
                ctx,
                pair.max_foot_ground_penetration_mm,
                budgets.max_foot_ground_penetration_mm
            ),
            hint: Some(
                "Verify posture height, pelvis compensation, or `.bclip` root translation so feet stay at or above Z = 0."
                    .into(),
            ),
        });
    }

    if pair.max_ik_error_mm > budgets.max_ik_error_mm {
        emitted_error = true;
        let (ctx, limb_detail) = if let Some(ft) = find_flagged_tick(pair, AuditFlagKind::WorstIkError)
        {
            let detail = worst_ik_pin_summary(pair, ft.tick)
                .map(|(r, l, _)| format!(" ({r}.{l})"))
                .unwrap_or_default();
            (format!("tick {} (node `{}`)", ft.tick, ft.node_id), detail)
        } else {
            ("simulated ticks".into(), String::new())
        };
        report.push(Diagnostic {
            code: "E1003".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}` {}{}: IK pin tracking error {:.1} mm exceeds budget {:.1} mm",
                scene.scene_id,
                pair_label,
                ctx,
                limb_detail,
                pair.max_ik_error_mm,
                budgets.max_ik_error_mm
            ),
            hint: Some(
                "Tighten `capture_radius_m`, adjust `ik_pins.offset_local`, or enable `allow_pelvis_compensation = true` on the reaching role."
                    .into(),
            ),
        });
    }

    if pair.max_hovering_pin_gap_mm > budgets.max_hovering_pin_gap_mm {
        emitted_error = true;
        report.push(Diagnostic {
            code: "E1003".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}`: hovering pinned limb gap {:.1} mm exceeds budget {:.1} mm",
                scene.scene_id,
                pair_label,
                pair.max_hovering_pin_gap_mm,
                budgets.max_hovering_pin_gap_mm
            ),
            hint: Some(
                "Shorten `capture_radius_m` or shift `ik_pins.offset_local` toward the target bone surface so the pinned hand makes contact."
                    .into(),
            ),
        });
    }

    if !budgets.allow_pole_flips && pair.pole_flips > 0 {
        emitted_error = true;
        let ctx = first_pole_flip_summary(pair)
            .map(|(tick, node, role, limb)| format!(" at tick {tick} (node `{node}`, {role}.{limb})"))
            .unwrap_or_default();
        report.push(Diagnostic {
            code: "E1004".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}`: {} IK pole-vector flip(s) detected{}",
                scene.scene_id, pair_label, pair.pole_flips, ctx
            ),
            hint: Some(
                "Set `ik_pins.pole_hint_bone` or offset the pole hint away from the shoulder-to-hand / hip-to-foot axis."
                    .into(),
            ),
        });
    }

    if pair.rom_violation_count > 0 {
        emitted_error = true;
        let mut grouped: BTreeMap<(&str, &str), (usize, f32, &RomViolation)> = BTreeMap::new();
        for v in &pair.rom_violations {
            let exc = (v.min_deg - v.angle_deg)
                .max(v.angle_deg - v.max_deg)
                .max(0.0);
            grouped
                .entry((v.role.as_str(), v.joint.as_str()))
                .and_modify(|(count, best_exc, best_v)| {
                    *count += 1;
                    if exc > *best_exc {
                        *best_exc = exc;
                        *best_v = v;
                    }
                })
                .or_insert((1, exc, v));
        }

        if grouped.is_empty() {
            report.push(Diagnostic {
                code: "E1005".into(),
                severity: Severity::Error,
                path: None,
                field: Some(field_tag.clone()),
                message: format!(
                    "scene `{}` pair `{}`: {} anatomical joint ROM violation(s)",
                    scene.scene_id, pair_label, pair.rom_violation_count
                ),
                hint: Some(
                    "Adjust `roles.max_knee_flex_deg`, `capture_radius_m`, IK pin offsets, or `.bclip` rotations."
                        .into(),
                ),
            });
        } else {
            for ((role, joint), (count, _, v)) in grouped {
                report.push(Diagnostic {
                    code: "E1005".into(),
                    severity: Severity::Error,
                    path: None,
                    field: Some(field_tag.clone()),
                    message: format!(
                        "scene `{}` pair `{}` tick {}: joint `{}.{}` angle {:.1} deg outside anatomical ROM [{:.1}, {:.1}] deg ({} sampled tick(s))",
                        scene.scene_id,
                        pair_label,
                        v.tick,
                        role,
                        joint,
                        v.angle_deg,
                        v.min_deg,
                        v.max_deg,
                        count
                    ),
                    hint: Some(
                        "Adjust `roles.max_knee_flex_deg`, `capture_radius_m`, IK targets, or `.bclip` joint curves to stay within ROM."
                            .into(),
                    ),
                });
            }
        }
    }

    if pair.max_foot_skate_mm_s > budgets.max_foot_skate_mm_s {
        emitted_error = true;
        report.push(Diagnostic {
            code: "E1006".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}`: planted foot skate {:.1} mm/s exceeds budget {:.1} mm/s",
                scene.scene_id, pair_label, pair.max_foot_skate_mm_s, budgets.max_foot_skate_mm_s
            ),
            hint: Some(
                "Stabilize root motion or anchor stance feet during standing/wall/seated nodes."
                    .into(),
            ),
        });
    }

    if pair.max_angular_velocity_deg_s > budgets.max_angular_velocity_deg_s {
        emitted_error = true;
        let ctx = find_flagged_tick(pair, AuditFlagKind::WorstVelocitySpike)
            .map(|f| format!(" tick {} (node `{}`)", f.tick, f.node_id))
            .unwrap_or_default();
        report.push(Diagnostic {
            code: "E1007".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}`{}: angular velocity spike {:.1} deg/s exceeds budget {:.1} deg/s",
                scene.scene_id,
                pair_label,
                ctx,
                pair.max_angular_velocity_deg_s,
                budgets.max_angular_velocity_deg_s
            ),
            hint: Some(
                "Smooth `.bclip` keyframes or lengthen `blend_in_sec` / `crossfade_sec` / `ik_pins.weight_curve` ramps."
                    .into(),
            ),
        });
    }

    if pair.max_loop_seam_deg > budgets.max_loop_seam_deg
        || pair.max_loop_seam_mm > budgets.max_loop_seam_mm
    {
        emitted_error = true;
        report.push(Diagnostic {
            code: "E1007".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!(
                "scene `{}` pair `{}`: loop seam discontinuity ({:.1} deg, {:.1} mm) exceeds budget ({:.1} deg, {:.1} mm)",
                scene.scene_id,
                pair_label,
                pair.max_loop_seam_deg,
                pair.max_loop_seam_mm,
                budgets.max_loop_seam_deg,
                budgets.max_loop_seam_mm
            ),
            hint: Some(
                "Match frame 0 and frame N-1 poses in looping `.bclip` clips so wrap transitions stay continuous."
                    .into(),
            ),
        });
    }

    for issue in pair.motion_checks.iter().filter_map(|c| c.issue.as_ref()) {
        emitted_error = true;
        report.push(Diagnostic {
            code: "E1009".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag.clone()),
            message: format!("scene `{}` pair `{}`: {issue}", scene.scene_id, pair_label),
            hint: Some("Check role mapping, bone channels and authored clip timing.".into()),
        });
    }
    if !pair.passed && !emitted_error {
        report.push(Diagnostic {
            code: "E1000".into(),
            severity: Severity::Error,
            path: None,
            field: Some(field_tag),
            message: format!(
                "scene `{}` pair `{}` failed audit: {}",
                scene.scene_id,
                pair_label,
                if pair.issues.is_empty() {
                    "unspecified pair failure".to_string()
                } else {
                    pair.issues.join("; ")
                }
            ),
            hint: None,
        });
    }
}

fn report_json(report: &mut AuditReport, options: &AuditCliOptions) -> serde_json::Result<String> {
    if !options.metrics_only {
        return serde_json::to_string_pretty(report);
    }
    #[derive(serde::Serialize)]
    struct Metrics<'a> {
        keyframes_omitted: bool,
        fps: u32,
        #[serde(flatten)]
        report: &'a AuditReport,
    }

    // Move only Vec headers. Restore all poses before propagating a serialization
    // error so review, contact sheets and programmatic callers retain the take.
    let frames: Vec<_> = report.scenes.iter_mut()
        .flat_map(|scene| &mut scene.pairs)
        .map(|pair| std::mem::take(&mut pair.keyframes))
        .collect();
    let result = serde_json::to_string_pretty(&Metrics {
        keyframes_omitted: true,
        fps: options.fps,
        report,
    });
    for (pair, saved) in report.scenes.iter_mut().flat_map(|scene| &mut scene.pairs).zip(frames) {
        pair.keyframes = saved;
    }
    result
}

/// Encode first, then create exclusively so a concurrent writer wins safely.
/// Clean up only when our own newly created file fails to write or sync.
fn write_glb(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::File::create_new(path)?;
    let result = file.write_all(bytes).and_then(|()| file.sync_all());
    if result.is_err() {
        drop(file);
        let _ = fs::remove_file(path);
    }
    result
}

/// Run the pack + `.bclip` loader and `audit_pack_set` for `options`, emitting `10xx` diagnostics
/// and optional JSON report / SVG contact sheets.
pub fn execute_audit(options: &AuditCliOptions) -> AuditExecution {
    let mut report = DiagnosticReport::new("audit");
    let mut exported_sheets = Vec::new();

    let empty_report = || AuditReport {
        entry_ablation: options.entry_ablation,
        mode: options.matrix,
        budgets: AuditBudgets::default(),
        passed: false,
        total_scenes: 0,
        total_pairs: 0,
        passed_pairs: 0,
        failed_pairs: 0,
        scenes: Vec::new(),
        stage1_ik_layer: options.stage1_ik_layer,
        canonical_pelvis: options.canonical_pelvis,
        blend_clearance: options.blend_clearance,
    };

    let qset = match load_packs_quarantined(&options.target) {
        Ok(q) => q,
        Err(issue) => {
            report.push(Diagnostic {
                code: issue.code.into(),
                severity: Severity::Error,
                path: issue
                    .path
                    .or_else(|| Some(options.target.display().to_string())),
                field: issue.pack_id,
                message: issue.message,
                hint: issue.hint,
            });
            return AuditExecution {
                audit_report: empty_report(),
                diagnostics: report,
                exported_sheets,
            };
        }
    };

    for qp in &qset.quarantined {
        for issue in &qp.issues {
            report.push(Diagnostic {
                code: issue.code.into(),
                severity: Severity::Error,
                path: issue
                    .path
                    .clone()
                    .or_else(|| Some(qp.path.display().to_string())),
                field: issue.pack_id.clone().or_else(|| qp.pack_id.clone()),
                message: issue.message.clone(),
                hint: issue.hint.clone(),
            });
        }
    }

    if qset.loaded.packs.is_empty() {
        if qset.quarantined.is_empty() {
            report.push(Diagnostic {
                code: "E0225".into(),
                severity: Severity::Error,
                path: Some(options.target.display().to_string()),
                field: None,
                message: "no `manifest.toml` files found at target path".into(),
                hint: Some(
                    "Pass a path to `manifest.toml`, a pack directory, or a folder of packs."
                        .into(),
                ),
            });
        }
        return AuditExecution {
            audit_report: empty_report(),
            diagnostics: report,
            exported_sheets,
        };
    }

    let mut config = AuditConfig {
        mode: options.matrix,
        contact_trace: options.contact_trace,
        entry_ablation: options.entry_ablation,
        fps: options.fps,
        max_ticks: options.fps as u64 * 10,
        profile: options.profile,
        stage1_ik_layer: options.stage1_ik_layer,
        canonical_pelvis: options.canonical_pelvis,
        blend_clearance: options.blend_clearance,
        ..AuditConfig::default()
    };

    let mut clips = BclipLibrary::new();
    for (pack, mpath) in qset.loaded.packs.iter().zip(&qset.loaded.manifest_paths) {
        let base_dir = match mpath.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        config
            .pack_base_dirs
            .insert(pack.pack.id.clone(), base_dir.clone());
        let clips_dir = pack.assets.clips_dir.as_deref().unwrap_or("clips");
        if let Err(err) = clips.load_dir_for_pack(&pack.pack.id, &base_dir, clips_dir) {
            report.push(Diagnostic {
                code: "E1000".into(),
                severity: Severity::Error,
                path: Some(base_dir.join(clips_dir).display().to_string()),
                field: Some(pack.pack.id.clone()),
                message: format!("failed to load `.bclip` files from `{clips_dir}`: {err}"),
                hint: Some("Verify every `.bclip` file in `assets.clips_dir` is a valid BCLP v1 binary.".into()),
            });
            return AuditExecution {
                audit_report: empty_report(),
                diagnostics: report,
                exported_sheets,
            };
        }
    }

    let audit_packs: Vec<PackManifest> = if let Some(scene_filter) = &options.scene {
        let mut available = Vec::new();
        for p in &qset.loaded.packs {
            for s in &p.scenes {
                available.push(format!("{}:{}", p.pack.id, s.id));
            }
        }
        let mut filtered = qset.loaded.packs.clone();
        for p in &mut filtered {
            let pid = p.pack.id.clone();
            p.scenes
                .retain(|s| s.id == *scene_filter || format!("{pid}:{}", s.id) == *scene_filter);
        }
        let matched_count: usize = filtered.iter().map(|p| p.scenes.len()).sum();
        if matched_count == 0 {
            report.push(Diagnostic {
                code: "E1000".into(),
                severity: Severity::Error,
                path: Some(options.target.display().to_string()),
                field: Some("--scene".into()),
                message: format!("scene `{scene_filter}` not found in loaded pack(s)"),
                hint: Some(if available.is_empty() {
                    "Loaded pack(s) define no scenes.".into()
                } else {
                    format!("Available scenes: {}", available.join(", "))
                }),
            });
            return AuditExecution {
                audit_report: empty_report(),
                diagnostics: report,
                exported_sheets,
            };
        }
        filtered
    } else {
        let total_scenes: usize = qset.loaded.packs.iter().map(|p| p.scenes.len()).sum();
        if total_scenes == 0 {
            report.push(Diagnostic {
                code: "E1000".into(),
                severity: Severity::Error,
                path: Some(options.target.display().to_string()),
                field: Some("scenes".into()),
                message: "loaded pack(s) define no scenes to audit".into(),
                hint: Some("Pass a pack directory containing at least one `[[scenes]]` entry.".into()),
            });
            return AuditExecution {
                audit_report: empty_report(),
                diagnostics: report,
                exported_sheets,
            };
        }
        qset.loaded.packs
    };

    if let Some((path, number)) = &options.glb {
        let mut scenes = audit_packs.iter().flat_map(|pack| &pack.scenes);
        let valid = scenes.next().is_some_and(|scene| {
            scene.tags.iter().any(|tag| tag == "shared_origin")
                && scene.roles.len() == 2
                && matches!(scene.nodes.as_slice(), [node] if !node.looping)
        }) && scenes.next().is_none();
        if !valid || !(1..=backlot_stage::build_matrix_pairs(config.mode).len()).contains(number) {
            report.push(Diagnostic {
                code: "E0002".into(),
                severity: Severity::Error,
                path: Some(path.display().to_string()),
                field: Some("--glb".into()),
                message: "GLB export requires one non-looping shared_origin scene with two roles and a valid matrix pair".into(),
                hint: Some("Use --scene <pack:scene> and --glb-pair <one-based number>.".into()),
            });
            return AuditExecution { audit_report: empty_report(), diagnostics: report, exported_sheets };
        }
        config.solved_pair = Some(*number);
    }
    if let Some(path) = &options.expect {
        match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|text| {
            backlot_stage::audit::MotionExpectations::parse(&text, &audit_packs, &clips)
        }) {
            Ok(motion) => config.motion = Some(motion),
            Err(message) => {
                report.push(Diagnostic {
                    code: "E1010".into(),
                    severity: Severity::Error,
                    path: Some(path.display().to_string()),
                    field: Some("--expect".into()),
                    message,
                    hint: Some("Use --scene to select one single-node pair with non-looping shared_origin or pair_align_facing = true.".into()),
                });
                return AuditExecution { audit_report: empty_report(), diagnostics: report, exported_sheets };
            }
        }
    }
    if options.review.is_some() {
        if !review::within_budget(&audit_packs, config.mode) {
            report.push(Diagnostic {
                code: "E0002".into(),
                severity: Severity::Error,
                path: Some(options.target.display().to_string()),
                field: Some("--review".into()),
                message: "review exceeds 100 actor simulations across the build matrix".into(),
                hint: Some("Choose a smaller pack, --scene <id> or --matrix fast.".into()),
            });
            return AuditExecution { audit_report: empty_report(), diagnostics: report, exported_sheets };
        }
        config.review_frames = true;
        config.sample_stride_ticks = u64::from((options.fps / 30).max(1));
    }

    let mut audit_report = audit_pack_set(&audit_packs, Some(&clips), &config);
    if let Some(mode) = options.entry_ablation {
        report.push(Diagnostic {
            code: "E1000".into(),
            severity: Severity::Error,
            path: None,
            field: Some("--entry-ablation".into()),
            message: format!("Entry ablation {mode:?} is diagnostic only and cannot pass audit."),
            hint: Some("Run again without --entry-ablation for an audit verdict.".into()),
        });
    }

    for issue in audit_prop_contracts(&audit_packs) {
        report.push(Diagnostic {
            code: issue.code,
            severity: Severity::Error,
            path: None,
            field: Some(issue.field),
            message: issue.message,
            hint: Some(issue.hint),
        });
    }

    for scene in &audit_report.scenes {
        if options.entry_ablation.is_some() && scene.entry_ablation.is_none() {
            report.push(Diagnostic {
                code: "W1000".into(),
                severity: Severity::Warning,
                path: None,
                field: Some(format!("{}:{}", scene.pack_id, scene.scene_id)),
                message: "Ignored --entry-ablation because the scene lacks the shared_origin tag.".into(),
                hint: None,
            });
        }
        for pair in &scene.pairs {
            if options.entry_ablation.is_some() && pair.issues.is_empty() {
                continue;
            }
            emit_pair_diagnostics(scene, pair, &audit_report.budgets, &mut report);
        }
    }

    let mut scene_id_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for scene in &audit_report.scenes {
        *scene_id_counts.entry(scene.scene_id.as_str()).or_insert(0) += 1;
    }

    if let Some(sheet_dir) = &options.render_sheet {
        if let Err(err) = fs::create_dir_all(sheet_dir) {
            report.push(Diagnostic {
                code: "E0004".into(),
                severity: Severity::Error,
                path: Some(sheet_dir.display().to_string()),
                field: None,
                message: format!("failed to create render-sheet directory: {err}"),
                hint: None,
            });
        } else {
            for scene in &audit_report.scenes {
                let disambiguate = scene_id_counts
                    .get(scene.scene_id.as_str())
                    .copied()
                    .unwrap_or(0)
                    > 1;
                let scene_slug = if disambiguate {
                    format!(
                        "{}__{}",
                        sanitize_slug(&scene.pack_id),
                        sanitize_slug(&scene.scene_id)
                    )
                } else {
                    sanitize_slug(&scene.scene_id)
                };

                for (idx, pair) in scene.pairs.iter().enumerate() {
                    let filename = format!(
                        "{scene_slug}__{:02}_{}_to_{}.svg",
                        idx + 1,
                        sanitize_slug(&pair.initiator_build),
                        sanitize_slug(&pair.target_build),
                    );
                    let svg_path = sheet_dir.join(filename);
                    let svg = render_contact_sheet_svg(&scene.scene_id, pair);
                    match fs::write(&svg_path, svg) {
                        Ok(()) => {
                            let path_str = svg_path.display().to_string();
                            exported_sheets.push(svg_path);
                            report.push(Diagnostic {
                                code: "I1002".into(),
                                severity: Severity::Info,
                                path: Some(path_str),
                                field: Some(format!(
                                    "{}:{} [{} -> {}]",
                                    scene.pack_id,
                                    scene.scene_id,
                                    pair.initiator_build,
                                    pair.target_build
                                )),
                                message: "exported 4-angle SVG contact sheet".into(),
                                hint: None,
                            });
                        }
                        Err(err) => {
                            report.push(Diagnostic {
                                code: "E0004".into(),
                                severity: Severity::Error,
                                path: Some(svg_path.display().to_string()),
                                field: None,
                                message: format!("failed to write SVG contact sheet: {err}"),
                                hint: None,
                            });
                        }
                    }
                }
            }
        }
    }

    if let Some(out_path) = &options.out_report {
        let write_res = (|| -> Result<(), String> {
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
            }
            let json = report_json(&mut audit_report, options).map_err(|e| e.to_string())?;
            fs::write(out_path, json).map_err(|e| e.to_string())
        })();
        match write_res {
            Ok(()) => report.push(Diagnostic {
                code: "I1001".into(),
                severity: Severity::Info,
                path: Some(out_path.display().to_string()),
                field: None,
                message: format!(
                    "exported full AuditReport JSON ({} scene(s), {} pair(s))",
                    audit_report.total_scenes, audit_report.total_pairs
                ),
                hint: None,
            }),
            Err(err) => report.push(Diagnostic {
                code: "E0004".into(),
                severity: Severity::Error,
                path: Some(out_path.display().to_string()),
                field: None,
                message: format!("failed to write audit report JSON: {err}"),
                hint: None,
            }),
        }
    }

    if let Some(path) = &options.review {
        let (code, severity, message) = match review::export(path, &audit_report, options.fps) {
            Ok(()) => ("I1004", Severity::Info, "exported offline motion review".to_owned()),
            Err(err) => ("E0004", Severity::Error, format!("failed to write motion review: {err}")),
        };
        report.push(Diagnostic {
            code: code.into(),
            severity,
            path: Some(path.display().to_string()),
            field: Some("--review".into()),
            message,
            hint: None,
        });
    }

    if let Some((path, number)) = &options.glb {
        let result = (|| {
            let [scene] = audit_report.scenes.as_slice() else {
                return Err("expected one audited scene".to_owned());
            };
            let frames = &scene.pairs.get(number - 1).ok_or("matrix pair unavailable")?.solved_take;
            if frames.is_empty() {
                return Err("incomplete take. Both fresh pose layers and matching clip clocks are required through the endpoint".to_owned());
            }
            let bytes = glb::encode(scene, *number, options.fps, options.stage1_ik_layer, frames)?;
            write_glb(path, &bytes).map_err(|e| e.to_string())?;
            Ok(frames.len())
        })();
        let (code, severity, message) = match result {
            Ok(count) => ("I1005", Severity::Info, format!("exported {count} solved frames for matrix pair {number}")),
            Err(e) => ("E0004", Severity::Error, format!("failed to export GLB for matrix pair {number}: {e}")),
        };
        report.push(Diagnostic {
            code: code.into(),
            severity,
            path: Some(path.display().to_string()),
            field: Some("--glb".into()),
            message,
            hint: None,
        });
    }

    let mut peak_unexp_pen = 0.0f32;
    let mut peak_ik_err = 0.0f32;
    let mut worst_ang_vel = 0.0f32;
    let mut total_rom_violations = 0usize;

    for scene in &audit_report.scenes {
        peak_unexp_pen = peak_unexp_pen.max(scene.worst_unexpected_penetration_mm);
        peak_ik_err = peak_ik_err.max(scene.worst_ik_error_mm);
        worst_ang_vel = worst_ang_vel.max(scene.worst_angular_velocity_deg_s);
        total_rom_violations += scene.total_rom_violations;

        report.push(Diagnostic {
            code: "I1000".into(),
            severity: Severity::Info,
            path: None,
            field: Some(format!("{}:{}", scene.pack_id, scene.scene_id)),
            message: format!(
                "scene `{}` ({:?}): pairs={}/{} passed, peak_pen={:.1}mm, max_ik_err={:.1}mm, ground_pen={:.1}mm, rom_violations={}, max_ang_vel={:.1}deg/s, pole_flips={}",
                scene.scene_id,
                scene.profile,
                scene.passed_pairs,
                scene.total_pairs,
                scene.worst_unexpected_penetration_mm,
                scene.worst_ik_error_mm,
                scene.worst_foot_ground_penetration_mm,
                scene.total_rom_violations,
                scene.worst_angular_velocity_deg_s,
                scene.total_pole_flips
            ),
            hint: None,
        });
        if let Some(clearance_mm) = scene.min_hand_to_entry_clearance_mm {
            let clamped = scene
                .pairs
                .iter()
                .filter(|p| p.hand_clearance_depth_clamped)
                .count();
            report.push(Diagnostic {
                code: "I1003".into(),
                severity: Severity::Info,
                path: None,
                field: Some(format!("{}:{}", scene.pack_id, scene.scene_id)),
                message: format!(
                    "scene `{}`: min_hand_to_entry_clearance={clearance_mm:.1}mm, \
                     probe_depth_capped_for_hand_clearance={clamped}/{} pairs",
                    scene.scene_id, scene.total_pairs
                ),
                hint: None,
            });
        }
    }

    report.push(Diagnostic {
        code: "I1000".into(),
        severity: Severity::Info,
        path: Some(options.target.display().to_string()),
        field: Some("summary".into()),
        message: format!(
            "audit summary ({:?} matrix{}{}, {} bclip(s)): scenes={}, pairs={}/{} passed, peak_pen={:.1}mm, max_ik_err={:.1}mm, rom_violations={}, worst_ang_vel={:.1}deg/s, passed={}",
            audit_report.mode,
            if audit_report.canonical_pelvis {
                ", stage-1 IK layer (offline canonical pelvis)"
            } else if audit_report.stage1_ik_layer {
                ", stage-1 IK layer"
            } else {
                ""
            },
            if audit_report.blend_clearance {
                ", offline blend clearance preview"
            } else {
                ""
            },
            clips.len(),
            audit_report.total_scenes,
            audit_report.passed_pairs,
            audit_report.total_pairs,
            peak_unexp_pen,
            peak_ik_err,
            total_rom_violations,
            worst_ang_vel,
            audit_report.passed
        ),
        hint: None,
    });

    AuditExecution {
        audit_report,
        diagnostics: report,
        exported_sheets,
    }
}

/// CLI entrypoint for `backlot-cli audit`.
pub fn cmd_audit(args: &[String], format: OutputFormat) -> ExitCode {
    if args.iter().any(|a| a == "--no-color") {
        set_no_color(true);
    }
    let options = match parse_audit_args(args) {
        Ok(opts) => opts,
        Err(diag) => {
            let mut report = DiagnosticReport::new("audit");
            report.push(*diag);
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let exec = execute_audit(&options);
    println!("{}", exec.diagnostics.render(format));
    if exec.diagnostics.ok && exec.audit_report.passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ============================================================================
// 4-Angle Multi-View SVG Contact Sheet Renderer
// ============================================================================

fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

#[inline]
fn scale3(v: [f32; 3], s: f32) -> [f32; 3] {
    [v[0] * s, v[1] * s, v[2] * s]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let len_sq = dot3(v, v);
    if len_sq.is_finite() && len_sq > 1e-10 {
        let inv = 1.0 / len_sq.sqrt();
        [v[0] * inv, v[1] * inv, v[2] * inv]
    } else {
        fallback
    }
}

fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !len_sq.is_finite() || len_sq <= 1e-8 {
        return v;
    }
    let inv = 1.0 / len_sq.sqrt();
    let u = [q[0] * inv, q[1] * inv, q[2] * inv];
    let s = q[3] * inv;
    let t = scale3(cross3(u, v), 2.0);
    add3(add3(v, scale3(t, s)), cross3(u, t))
}

#[derive(Debug, Clone, Copy)]
enum ViewAngle {
    Side,
    Front,
    TopDown,
    Isometric,
}

#[derive(Debug, Clone, Copy)]
struct ViewBasis {
    angle: ViewAngle,
    title: &'static str,
    axis_h: &'static str,
    axis_v: &'static str,
    e1: [f32; 3],
    e2: [f32; 3],
    depth: [f32; 3],
}

fn view_bases() -> [ViewBasis; 4] {
    let az = 38.0_f32.to_radians();
    let el = 25.0_f32.to_radians();
    let toward_cam = normalize3(
        [el.cos() * az.cos(), -el.cos() * az.sin(), el.sin()],
        [0.7, -0.5, 0.4],
    );
    let iso_e1 = normalize3([az.sin(), az.cos(), 0.0], [0.6, 0.8, 0.0]);
    let iso_e2 = normalize3(cross3(toward_cam, iso_e1), [0.0, 0.0, 1.0]);

    [
        ViewBasis {
            angle: ViewAngle::Side,
            title: "Side View (Y, Z)",
            axis_h: "Y",
            axis_v: "Z",
            e1: [0.0, 1.0, 0.0],
            e2: [0.0, 0.0, 1.0],
            depth: [1.0, 0.0, 0.0],
        },
        ViewBasis {
            angle: ViewAngle::Front,
            title: "Front View (X, Z)",
            axis_h: "X",
            axis_v: "Z",
            e1: [1.0, 0.0, 0.0],
            e2: [0.0, 0.0, 1.0],
            depth: [0.0, -1.0, 0.0],
        },
        ViewBasis {
            angle: ViewAngle::TopDown,
            title: "Top-Down View (X, Y)",
            axis_h: "X",
            axis_v: "Y",
            e1: [1.0, 0.0, 0.0],
            e2: [0.0, 1.0, 0.0],
            depth: [0.0, 0.0, 1.0],
        },
        ViewBasis {
            angle: ViewAngle::Isometric,
            title: "3/4 Isometric View (iso_x, iso_y)",
            axis_h: "iso_x",
            axis_v: "iso_y",
            e1: iso_e1,
            e2: iso_e2,
            depth: toward_cam,
        },
    ]
}

impl ViewBasis {
    fn project(&self, p: [f32; 3]) -> (f32, f32, f32) {
        (dot3(p, self.e1), dot3(p, self.e2), dot3(p, self.depth))
    }
}

struct SelectedFrame<'a> {
    frame: &'a AuditKeyFrame,
    badge: String,
    is_critical: bool,
}

fn flag_kind_label(kind: AuditFlagKind) -> &'static str {
    match kind {
        AuditFlagKind::WorstPenetration => "WORST PENETRATION",
        AuditFlagKind::FirstUnexpectedPenetrationOverBudget => "FIRST OVERLAP OVER LIMIT",
        AuditFlagKind::WorstIkError => "WORST IK ERROR",
        AuditFlagKind::PeakContactOrHit => "PEAK CONTACT / HIT",
        AuditFlagKind::WorstVelocitySpike => "VELOCITY SPIKE",
        AuditFlagKind::WorstGroundPenetration => "GROUND PENETRATION",
        AuditFlagKind::PoleFlip => "POLE FLIP",
        AuditFlagKind::RomViolation => "ROM VIOLATION",
    }
}

fn reason_badge(reason: &str) -> String {
    match reason {
        "first_unexpected_penetration_over_budget" => "FIRST OVERLAP OVER LIMIT".into(),
        "worst_penetration" => "WORST PENETRATION".into(),
        "worst_ik_error" => "WORST IK ERROR".into(),
        "peak_contact_or_hit" => "PEAK CONTACT / HIT".into(),
        "worst_velocity_spike" => "VELOCITY SPIKE".into(),
        "worst_ground_penetration" => "GROUND PENETRATION".into(),
        "sampled" => "SAMPLED FRAME".into(),
        other => other.to_ascii_uppercase(),
    }
}

fn select_contact_frames(pair: &AuditPairResult) -> Vec<SelectedFrame<'_>> {
    if pair.keyframes.is_empty() {
        return Vec::new();
    }

    let mut chosen_ticks: BTreeSet<u64> = BTreeSet::new();
    let mut selected: Vec<SelectedFrame<'_>> = Vec::new();

    // 1. Prioritize worst unexpected penetration keyframe first (critical body-clipping evidence).
    if let Some((kf, _)) = worst_penetration_sample(pair, false) {
        if chosen_ticks.insert(kf.tick) {
            selected.push(SelectedFrame {
                frame: kf,
                badge: "UNEXP PENETRATION".into(),
                is_critical: true,
            });
        }
    }

    // 2. Add flagged ticks whose categories actually matter or failed, in priority order.
    let defaults = AuditBudgets::default();
    let priority_order = [
        (AuditFlagKind::WorstPenetration, true),
        (AuditFlagKind::PeakContactOrHit, false),
        (AuditFlagKind::WorstIkError, pair.max_ik_error_mm > defaults.max_ik_error_mm),
        (
            AuditFlagKind::WorstGroundPenetration,
            pair.max_foot_ground_penetration_mm > defaults.max_foot_ground_penetration_mm,
        ),
        (
            AuditFlagKind::WorstVelocitySpike,
            pair.max_angular_velocity_deg_s > defaults.max_angular_velocity_deg_s,
        ),
    ];

    for (kind, active_failure) in priority_order {
        if selected.len() >= 4 {
            break;
        }
        let include = active_failure
            || matches!(
                kind,
                AuditFlagKind::WorstPenetration | AuditFlagKind::PeakContactOrHit
            );
        if !include {
            continue;
        }
        if let Some(ft) = pair.flagged_ticks.iter().find(|f| f.kind == kind) {
            if let Some(kf) = pair.keyframes.iter().min_by_key(|k| k.tick.abs_diff(ft.tick)) {
                if chosen_ticks.insert(kf.tick) {
                    selected.push(SelectedFrame {
                        frame: kf,
                        badge: flag_kind_label(kind).to_string(),
                        is_critical: active_failure,
                    });
                }
            }
        }
    }

    // 3. Add earliest active playing node frame if room remains.
    if selected.len() < 4 {
        if let Some(kf) = pair
            .keyframes
            .iter()
            .find(|k| k.node_id != "stage1:approach" && k.node_id != "idle" && !chosen_ticks.contains(&k.tick))
        {
            chosen_ticks.insert(kf.tick);
            selected.push(SelectedFrame {
                frame: kf,
                badge: "SCENE ENTRY".into(),
                is_critical: false,
            });
        }
    }

    // 4. Fill up to 4 frames from remaining flagged ticks or sampled keyframes.
    if selected.len() < 4 {
        let mut remaining: Vec<&AuditKeyFrame> = pair
            .keyframes
            .iter()
            .filter(|k| !chosen_ticks.contains(&k.tick))
            .collect();
        remaining.sort_by(|a, b| {
            let a_pen = a.penetrations.first().map_or(0.0, |p| p.depth_mm);
            let b_pen = b.penetrations.first().map_or(0.0, |p| p.depth_mm);
            b_pen.total_cmp(&a_pen).then_with(|| a.tick.cmp(&b.tick))
        });

        for kf in remaining {
            if selected.len() >= 4 {
                break;
            }
            if chosen_ticks.insert(kf.tick) {
                let badge = if kf.reason != "sampled" {
                    reason_badge(&kf.reason)
                } else if kf.node_id == "stage1:approach" {
                    "APPROACH".into()
                } else {
                    "KEYFRAME".into()
                };
                selected.push(SelectedFrame {
                    frame: kf,
                    badge,
                    is_critical: false,
                });
            }
        }
    }

    selected.sort_by_key(|s| s.frame.tick);
    selected
}

#[derive(Debug, Clone, Copy)]
struct WorldBounds3D {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
    min_z: f32,
    max_z: f32,
}

impl WorldBounds3D {
    fn compute(frames: &[SelectedFrame<'_>]) -> Self {
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut min_z = 0.0f32;
        let mut max_z = 1.75f32;

        let mut include = |p: [f32; 3], r: f32| {
            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                return;
            }
            let pad = if r.is_finite() { r.max(0.0) } else { 0.0 };
            min_x = min_x.min(p[0] - pad);
            max_x = max_x.max(p[0] + pad);
            min_y = min_y.min(p[1] - pad);
            max_y = max_y.max(p[1] + pad);
            min_z = min_z.min(p[2] - pad);
            max_z = max_z.max(p[2] + pad);
        };

        for sf in frames {
            for pose in &sf.frame.poses {
                for &(_, tf) in &pose.bones {
                    include(tf.position, 0.06);
                }
            }
            for vol in &sf.frame.volumes {
                for (_, ell) in vol.ellipsoids() {
                    let rmax = ell.radii[0].max(ell.radii[1]).max(ell.radii[2]);
                    include(ell.center, rmax);
                }
                for (_, cap) in vol.capsules() {
                    include(cap.start, cap.radius);
                    include(cap.end, cap.radius);
                }
            }
            for pen in &sf.frame.penetrations {
                include(pen.witness_a, 0.05);
                include(pen.witness_b, 0.05);
            }
        }

        if !min_x.is_finite() {
            min_x = -0.6;
            max_x = 0.6;
            min_y = -0.5;
            max_y = 1.2;
        }

        let pad_xy = 0.22;
        let pad_z_top = 0.16;
        min_x -= pad_xy;
        max_x += pad_xy;
        min_y -= pad_xy;
        max_y += pad_xy;
        min_z = (min_z - 0.06).min(-0.04);
        max_z += pad_z_top;

        if (max_x - min_x) < 1.0 {
            let mid = 0.5 * (min_x + max_x);
            min_x = mid - 0.5;
            max_x = mid + 0.5;
        }
        if (max_y - min_y) < 1.0 {
            let mid = 0.5 * (min_y + max_y);
            min_y = mid - 0.5;
            max_y = mid + 0.5;
        }

        Self {
            min_x,
            max_x,
            min_y,
            max_y,
            min_z,
            max_z,
        }
    }

    fn corners(&self) -> [[f32; 3]; 8] {
        [
            [self.min_x, self.min_y, self.min_z],
            [self.max_x, self.min_y, self.min_z],
            [self.min_x, self.max_y, self.min_z],
            [self.max_x, self.max_y, self.min_z],
            [self.min_x, self.min_y, self.max_z],
            [self.max_x, self.min_y, self.max_z],
            [self.min_x, self.max_y, self.max_z],
            [self.max_x, self.max_y, self.max_z],
        ]
    }
}

#[derive(Debug, Clone, Copy)]
struct PanelRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

#[derive(Debug, Clone, Copy)]
struct PanelTransform {
    basis: ViewBasis,
    u_min: f32,
    u_max: f32,
    v_min: f32,
    v_max: f32,
    u_mid: f32,
    v_mid: f32,
    plot_cx: f32,
    plot_cy: f32,
    scale: f32,
}

impl PanelTransform {
    fn new(basis: ViewBasis, bounds: WorldBounds3D, plot: PanelRect) -> Self {
        let mut u_min = f32::INFINITY;
        let mut u_max = f32::NEG_INFINITY;
        let mut v_min = f32::INFINITY;
        let mut v_max = f32::NEG_INFINITY;
        for c in bounds.corners() {
            let (u, v, _) = basis.project(c);
            u_min = u_min.min(u);
            u_max = u_max.max(u);
            v_min = v_min.min(v);
            v_max = v_max.max(v);
        }
        let span_u = (u_max - u_min).max(0.6);
        let span_v = (v_max - v_min).max(0.6);
        let scale = (plot.w / span_u).min(plot.h / span_v);
        Self {
            basis,
            u_min,
            u_max,
            v_min,
            v_max,
            u_mid: 0.5 * (u_min + u_max),
            v_mid: 0.5 * (v_min + v_max),
            plot_cx: plot.x + plot.w * 0.5,
            plot_cy: plot.y + plot.h * 0.5,
            scale,
        }
    }

    fn project_px(self, p: [f32; 3]) -> (f32, f32, f32) {
        let (u, v, d) = self.basis.project(p);
        let px = self.plot_cx + (u - self.u_mid) * self.scale;
        let py = self.plot_cy - (v - self.v_mid) * self.scale;
        (px, py, d)
    }

    fn uv_to_px(self, u: f32, v: f32) -> (f32, f32) {
        let px = self.plot_cx + (u - self.u_mid) * self.scale;
        let py = self.plot_cy - (v - self.v_mid) * self.scale;
        (px, py)
    }
}

#[derive(Debug, Clone, Copy)]
struct ActorPalette {
    volume_fill: &'static str,
    volume_rim: &'static str,
    bone: &'static str,
    joint: &'static str,
}

fn actor_palette(idx: usize) -> ActorPalette {
    match idx {
        0 => ActorPalette {
            volume_fill: "#06b6d4",
            volume_rim: "#22d3ee",
            bone: "#67e8f9",
            joint: "#ecfeff",
        },
        1 => ActorPalette {
            volume_fill: "#ec4899",
            volume_rim: "#f472b6",
            bone: "#f9a8d4",
            joint: "#fdf2f8",
        },
        2 => ActorPalette {
            volume_fill: "#f59e0b",
            volume_rim: "#fbbf24",
            bone: "#fcd34d",
            joint: "#fffbeb",
        },
        _ => ActorPalette {
            volume_fill: "#10b981",
            volume_rim: "#34d399",
            bone: "#6ee7b7",
            joint: "#ecfdf5",
        },
    }
}

fn actor_index_for_role(poses: &[ActorRigPose], role: &str, fallback: usize) -> usize {
    poses
        .iter()
        .position(|p| p.role == role)
        .unwrap_or(fallback)
}

enum DepthDrawable<'a> {
    Ellipsoid {
        depth: f32,
        palette: ActorPalette,
        ell: &'a OrientedEllipsoid,
    },
    Capsule {
        depth: f32,
        palette: ActorPalette,
        cap: &'a OrientedCapsule,
    },
}

fn draw_grid(svg: &mut String, xf: &PanelTransform, bounds: WorldBounds3D, plot: PanelRect) {
    let step = 0.5f32;
    match xf.basis.angle {
        ViewAngle::Side | ViewAngle::Front => {
            let u_start = (xf.u_min / step).floor() as i32;
            let u_end = (xf.u_max / step).ceil() as i32;
            for iu in u_start..=u_end {
                let u = iu as f32 * step;
                let (px, _) = xf.uv_to_px(u, 0.0);
                let stroke = if iu == 0 { "#334155" } else { "#1e293b" };
                let _ = writeln!(
                    svg,
                    "<line x1=\"{px:.1}\" y1=\"{:.1}\" x2=\"{px:.1}\" y2=\"{:.1}\" stroke=\"{stroke}\" stroke-width=\"1\" />",
                    plot.y,
                    plot.y + plot.h
                );
            }
            let v_start = (xf.v_min / step).floor() as i32;
            let v_end = (xf.v_max / step).ceil() as i32;
            for iv in v_start..=v_end {
                let v = iv as f32 * step;
                let (_, py) = xf.uv_to_px(0.0, v);
                if iv == 0 {
                    let _ = writeln!(
                        svg,
                        "<line x1=\"{:.1}\" y1=\"{py:.1}\" x2=\"{:.1}\" y2=\"{py:.1}\" stroke=\"#64748b\" stroke-width=\"1.4\" stroke-dasharray=\"5,3\" />",
                        plot.x,
                        plot.x + plot.w
                    );
                    let _ = writeln!(
                        svg,
                        "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"9\" fill=\"#94a3b8\">Z=0</text>",
                        plot.x + 4.0,
                        py - 3.0
                    );
                } else {
                    let _ = writeln!(
                        svg,
                        "<line x1=\"{:.1}\" y1=\"{py:.1}\" x2=\"{:.1}\" y2=\"{py:.1}\" stroke=\"#1e293b\" stroke-width=\"1\" />",
                        plot.x,
                        plot.x + plot.w
                    );
                }
            }
        }
        ViewAngle::TopDown => {
            let u_start = (xf.u_min / step).floor() as i32;
            let u_end = (xf.u_max / step).ceil() as i32;
            for iu in u_start..=u_end {
                let u = iu as f32 * step;
                let (px, _) = xf.uv_to_px(u, 0.0);
                let stroke = if iu == 0 { "#334155" } else { "#1e293b" };
                let _ = writeln!(
                    svg,
                    "<line x1=\"{px:.1}\" y1=\"{:.1}\" x2=\"{px:.1}\" y2=\"{:.1}\" stroke=\"{stroke}\" stroke-width=\"1\" />",
                    plot.y,
                    plot.y + plot.h
                );
            }
            let v_start = (xf.v_min / step).floor() as i32;
            let v_end = (xf.v_max / step).ceil() as i32;
            for iv in v_start..=v_end {
                let v = iv as f32 * step;
                let (_, py) = xf.uv_to_px(0.0, v);
                let stroke = if iv == 0 { "#334155" } else { "#1e293b" };
                let _ = writeln!(
                    svg,
                    "<line x1=\"{:.1}\" y1=\"{py:.1}\" x2=\"{:.1}\" y2=\"{py:.1}\" stroke=\"{stroke}\" stroke-width=\"1\" />",
                    plot.x,
                    plot.x + plot.w
                );
            }
        }
        ViewAngle::Isometric => {
            let gx_min = (bounds.min_x / step).floor() as i32;
            let gx_max = (bounds.max_x / step).ceil() as i32;
            let gy_min = (bounds.min_y / step).floor() as i32;
            let gy_max = (bounds.max_y / step).ceil() as i32;
            for ix in gx_min..=gx_max {
                let x = ix as f32 * step;
                let (x1, y1, _) = xf.project_px([x, gy_min as f32 * step, 0.0]);
                let (x2, y2, _) = xf.project_px([x, gy_max as f32 * step, 0.0]);
                let stroke = if ix == 0 { "#475569" } else { "#1e293b" };
                let _ = writeln!(
                    svg,
                    "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{stroke}\" stroke-width=\"1\" />"
                );
            }
            for iy in gy_min..=gy_max {
                let y = iy as f32 * step;
                let (x1, y1, _) = xf.project_px([gx_min as f32 * step, y, 0.0]);
                let (x2, y2, _) = xf.project_px([gx_max as f32 * step, y, 0.0]);
                let stroke = if iy == 0 { "#475569" } else { "#1e293b" };
                let _ = writeln!(
                    svg,
                    "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{stroke}\" stroke-width=\"1\" />"
                );
            }
        }
    }
}

fn draw_projected_ellipsoid(
    svg: &mut String,
    xf: &PanelTransform,
    ell: &OrientedEllipsoid,
    palette: ActorPalette,
) {
    let (cx, cy, _) = xf.project_px(ell.center);
    let axes = [
        scale3(quat_rotate_vec3(ell.rotation, [1.0, 0.0, 0.0]), ell.radii[0].max(1e-3)),
        scale3(quat_rotate_vec3(ell.rotation, [0.0, 1.0, 0.0]), ell.radii[1].max(1e-3)),
        scale3(quat_rotate_vec3(ell.rotation, [0.0, 0.0, 1.0]), ell.radii[2].max(1e-3)),
    ];

    let mut s_xx = 0.0f32;
    let mut s_xy = 0.0f32;
    let mut s_yy = 0.0f32;
    for a in axes {
        let pu = dot3(a, xf.basis.e1);
        let pv = dot3(a, xf.basis.e2);
        s_xx += pu * pu;
        s_xy += pu * pv;
        s_yy += pv * pv;
    }

    let trace = s_xx + s_yy;
    let diff = s_xx - s_yy;
    let disc = (diff * diff + 4.0 * s_xy * s_xy).max(0.0).sqrt();
    let rx = (0.5 * (trace + disc)).max(1e-6).sqrt() * xf.scale;
    let ry = (0.5 * (trace - disc)).max(1e-6).sqrt() * xf.scale;
    let angle_deg = -(0.5 * (2.0 * s_xy).atan2(diff)).to_degrees();

    let _ = writeln!(
        svg,
        "<ellipse cx=\"{cx:.1}\" cy=\"{cy:.1}\" rx=\"{rx:.1}\" ry=\"{ry:.1}\" transform=\"rotate({angle_deg:.1} {cx:.1} {cy:.1})\" fill=\"{}\" fill-opacity=\"0.24\" stroke=\"{}\" stroke-width=\"1.3\" stroke-opacity=\"0.78\" />",
        palette.volume_fill, palette.volume_rim
    );
}

fn draw_projected_capsule(
    svg: &mut String,
    xf: &PanelTransform,
    cap: &OrientedCapsule,
    palette: ActorPalette,
) {
    let (x1, y1, _) = xf.project_px(cap.start);
    let (x2, y2, _) = xf.project_px(cap.end);
    let r_px = (cap.radius.max(0.005) * xf.scale).max(1.5);
    let seg_len = (x2 - x1).hypot(y2 - y1);

    if seg_len < 0.75 {
        let mx = 0.5 * (x1 + x2);
        let my = 0.5 * (y1 + y2);
        let _ = writeln!(
            svg,
            "<circle cx=\"{mx:.1}\" cy=\"{my:.1}\" r=\"{r_px:.1}\" fill=\"{}\" fill-opacity=\"0.24\" stroke=\"{}\" stroke-width=\"1.1\" stroke-opacity=\"0.65\" />",
            palette.volume_fill, palette.volume_rim
        );
    } else {
        let _ = writeln!(
            svg,
            "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{}\" stroke-width=\"{:.1}\" stroke-linecap=\"round\" stroke-opacity=\"0.42\" />",
            palette.volume_rim,
            r_px * 2.0 + 1.4
        );
        let _ = writeln!(
            svg,
            "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{}\" stroke-width=\"{:.1}\" stroke-linecap=\"round\" stroke-opacity=\"0.24\" />",
            palette.volume_fill,
            r_px * 2.0
        );
    }
}

fn find_bone_transform(bones: &[(u16, TransformPod)], bone_id: u16) -> Option<TransformPod> {
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
}

fn draw_skeleton_chain(
    svg: &mut String,
    xf: &PanelTransform,
    pose: &ActorRigPose,
    palette: ActorPalette,
) {
    for &(bone_id, parent_opt) in &BIPED_V1_PARENTS {
        let Some(parent_id) = parent_opt else {
            continue;
        };
        let (Some(child_tf), Some(parent_tf)) = (
            find_bone_transform(&pose.bones, bone_id),
            find_bone_transform(&pose.bones, parent_id),
        ) else {
            continue;
        };
        let (x1, y1, _) = xf.project_px(parent_tf.position);
        let (x2, y2, _) = xf.project_px(child_tf.position);
        let _ = writeln!(
            svg,
            "<line x1=\"{x1:.1}\" y1=\"{y1:.1}\" x2=\"{x2:.1}\" y2=\"{y2:.1}\" stroke=\"{}\" stroke-width=\"1.8\" stroke-linecap=\"round\" stroke-opacity=\"0.92\" />",
            palette.bone
        );
    }

    for &(bone_id, _) in &BIPED_V1_PARENTS {
        if let Some(tf) = find_bone_transform(&pose.bones, bone_id) {
            let (px, py, _) = xf.project_px(tf.position);
            let _ = writeln!(
                svg,
                "<circle cx=\"{px:.1}\" cy=\"{py:.1}\" r=\"2.0\" fill=\"{}\" fill-opacity=\"0.95\" />",
                palette.joint
            );
        }
    }

    for pin in &pose.ik_pins_applied {
        let (tx, ty, _) = xf.project_px(pin.target_world);
        let pin_color = if pin.error_mm > 35.0 || pin.pole_flip_detected {
            "#fbbf24"
        } else {
            "#34d399"
        };
        let _ = writeln!(
            svg,
            "<circle cx=\"{tx:.1}\" cy=\"{ty:.1}\" r=\"3.5\" fill=\"none\" stroke=\"{pin_color}\" stroke-width=\"1.3\" />"
        );
    }
}

fn draw_penetration_witnesses(
    svg: &mut String,
    xf: &PanelTransform,
    penetrations: &[PenetrationSample],
    plot: PanelRect,
) {
    if penetrations.is_empty() {
        return;
    }

    // Prioritize unexpected penetrations first, then deepest overlaps.
    let mut ordered: Vec<&PenetrationSample> = penetrations.iter().collect();
    ordered.sort_by(|a, b| {
        let a_unexp = !a.expected || a.depth_mm > a.allowed_squish_mm;
        let b_unexp = !b.expected || b.depth_mm > b.allowed_squish_mm;
        b_unexp
            .cmp(&a_unexp)
            .then_with(|| b.depth_mm.total_cmp(&a.depth_mm))
    });

    let plot_cx = plot.x + plot.w * 0.5;
    let plot_cy = plot.y + plot.h * 0.5;

    for (idx, pen) in ordered.iter().take(4).enumerate() {
        let is_unexpected = !pen.expected || pen.depth_mm > pen.allowed_squish_mm;
        let stroke = if is_unexpected { "#ff3b30" } else { "#fb923c" };
        let marker_id = if is_unexpected {
            "pen-arrow-red"
        } else {
            "pen-arrow-amber"
        };

        let (ax, ay, _) = xf.project_px(pen.witness_a);
        let (bx, by, _) = xf.project_px(pen.witness_b);
        let (mx, my, _) = xf.project_px(pen.midpoint);

        if (bx - ax).hypot(by - ay) >= 4.0 {
            let _ = writeln!(
                svg,
                "<line x1=\"{ax:.1}\" y1=\"{ay:.1}\" x2=\"{bx:.1}\" y2=\"{by:.1}\" stroke=\"{stroke}\" stroke-width=\"2.2\" />"
            );
        }

        let _ = writeln!(
            svg,
            "<circle cx=\"{mx:.1}\" cy=\"{my:.1}\" r=\"4.5\" fill=\"{stroke}\" fill-opacity=\"0.28\" stroke=\"{stroke}\" stroke-width=\"1.6\" />"
        );

        let dir_x = if mx >= plot_cx { 1.0 } else { -1.0 };
        let dir_y = if my >= plot_cy { 1.0 } else { -1.0 };
        let y_stagger = (idx as f32) * 16.0 * dir_y;
        let lx = (mx + dir_x * 32.0).clamp(plot.x + 34.0, plot.x + plot.w - 34.0);
        let ly = (my + dir_y * 22.0 + y_stagger).clamp(plot.y + 14.0, plot.y + plot.h - 12.0);

        let arrow_tip_x = mx + (lx - mx).signum() * 5.0;
        let arrow_tip_y = my + (ly - my).signum() * 5.0;
        let _ = writeln!(
            svg,
            "<line x1=\"{lx:.1}\" y1=\"{ly:.1}\" x2=\"{arrow_tip_x:.1}\" y2=\"{arrow_tip_y:.1}\" stroke=\"{stroke}\" stroke-width=\"1.6\" marker-end=\"url(#{marker_id})\" />"
        );

        let label = format!("{:.1} mm", pen.depth_mm);
        let box_w = (label.len() as f32) * 6.2 + 8.0;
        let _ = writeln!(
            svg,
            "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{box_w:.1}\" height=\"14\" rx=\"3\" fill=\"#090d16\" fill-opacity=\"0.92\" stroke=\"{stroke}\" stroke-width=\"1\" />",
            lx - box_w * 0.5,
            ly - 7.0
        );
        let _ = writeln!(
            svg,
            "<text x=\"{lx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"9.5\" font-weight=\"700\" fill=\"{stroke}\">{label}</text>",
            ly + 3.2
        );
    }
}

fn draw_panel(
    svg: &mut String,
    row_idx: usize,
    panel_idx: usize,
    basis: ViewBasis,
    sf: Option<&SelectedFrame<'_>>,
    bounds: WorldBounds3D,
    panel: PanelRect,
) {
    let header_h = 26.0;
    let pad = 12.0;
    let plot = PanelRect {
        x: panel.x + pad,
        y: panel.y + header_h + 6.0,
        w: panel.w - pad * 2.0,
        h: panel.h - header_h - pad - 6.0,
    };
    let clip_id = format!("clip_r{row_idx}_p{panel_idx}");

    let _ = writeln!(
        svg,
        "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" rx=\"8\" fill=\"#111827\" stroke=\"#1f2937\" stroke-width=\"1.2\" />",
        panel.x, panel.y, panel.w, panel.h
    );
    let _ = writeln!(
        svg,
        "<line x1=\"{:.1}\" y1=\"{:.1}\" x2=\"{:.1}\" y2=\"{:.1}\" stroke=\"#1f2937\" stroke-width=\"1\" />",
        panel.x,
        panel.y + header_h,
        panel.x + panel.w,
        panel.y + header_h
    );
    let _ = writeln!(
        svg,
        "<text x=\"{:.1}\" y=\"{:.1}\" font-size=\"11\" font-weight=\"600\" fill=\"#e2e8f0\">{}</text>",
        panel.x + 10.0,
        panel.y + 17.0,
        escape_xml(basis.title)
    );
    let _ = writeln!(
        svg,
        "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"9.5\" fill=\"#64748b\">{}/{}</text>",
        panel.x + panel.w - 10.0,
        panel.y + 17.0,
        basis.axis_h,
        basis.axis_v
    );

    let xf = PanelTransform::new(basis, bounds, plot);

    let _ = writeln!(
        svg,
        "<defs><clipPath id=\"{clip_id}\"><rect x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" /></clipPath></defs>",
        plot.x, plot.y, plot.w, plot.h
    );
    let _ = writeln!(svg, "<g clip-path=\"url(#{clip_id})\">");

    draw_grid(svg, &xf, bounds, plot);

    if let Some(sf) = sf {
        let frame = sf.frame;
        let mut drawables: Vec<DepthDrawable<'_>> = Vec::new();
        for (vol_idx, vol) in frame.volumes.iter().enumerate() {
            let a_idx = actor_index_for_role(&frame.poses, &vol.role, vol_idx);
            let palette = actor_palette(a_idx);
            for (_, ell) in vol.ellipsoids() {
                drawables.push(DepthDrawable::Ellipsoid {
                    depth: dot3(ell.center, basis.depth),
                    palette,
                    ell,
                });
            }
            for (_, cap) in vol.capsules() {
                let mid = scale3(add3(cap.start, cap.end), 0.5);
                drawables.push(DepthDrawable::Capsule {
                    depth: dot3(mid, basis.depth),
                    palette,
                    cap,
                });
            }
        }
        drawables.sort_by(|a, b| {
            let da = match a {
                DepthDrawable::Ellipsoid { depth, .. } => *depth,
                DepthDrawable::Capsule { depth, .. } => *depth,
            };
            let db = match b {
                DepthDrawable::Ellipsoid { depth, .. } => *depth,
                DepthDrawable::Capsule { depth, .. } => *depth,
            };
            da.total_cmp(&db)
        });

        for item in drawables {
            match item {
                DepthDrawable::Ellipsoid { palette, ell, .. } => {
                    draw_projected_ellipsoid(svg, &xf, ell, palette);
                }
                DepthDrawable::Capsule { palette, cap, .. } => {
                    draw_projected_capsule(svg, &xf, cap, palette);
                }
            }
        }

        let mut pose_order: Vec<(f32, usize, &ActorRigPose)> = frame
            .poses
            .iter()
            .enumerate()
            .map(|(idx, pose)| (dot3(pose.root.position, basis.depth), idx, pose))
            .collect();
        pose_order.sort_by(|a, b| a.0.total_cmp(&b.0));

        for (_, idx, pose) in pose_order {
            draw_skeleton_chain(svg, &xf, pose, actor_palette(idx));
        }

        draw_penetration_witnesses(svg, &xf, &frame.penetrations, plot);
    } else {
        let _ = writeln!(
            svg,
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"11\" fill=\"#64748b\">No keyframes captured</text>",
            plot.x + plot.w * 0.5,
            plot.y + plot.h * 0.5
        );
    }

    let _ = writeln!(svg, "</g>");
}

/// Render a dark-themed 4-panel multi-angle SVG contact sheet (`Side`, `Front`, `Top-Down`, `Isometric`)
/// across up to 4 most informative [`AuditKeyFrame`]s of `pair`.
pub fn render_contact_sheet_svg(scene_id: &str, pair: &AuditPairResult) -> String {
    let selected = select_contact_frames(pair);
    let rows = selected.len().max(1);
    let bounds = WorldBounds3D::compute(&selected);
    let bases = view_bases();

    let sheet_w = 1360.0f32;
    let margin_x = 20.0f32;
    let header_h = 94.0f32;
    let strip_hdr_h = 28.0f32;
    let panel_gap = 12.0f32;
    let panel_w = (sheet_w - margin_x * 2.0 - panel_gap * 3.0) / 4.0;
    let panel_h = 286.0f32;
    let row_gap = 16.0f32;
    let row_h = strip_hdr_h + panel_h + row_gap;
    let sheet_h = header_h + (rows as f32) * row_h + 14.0;

    let mut svg = String::with_capacity(32 * 1024);
    let _ = writeln!(
        svg,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{sheet_w:.0}\" height=\"{sheet_h:.0}\" viewBox=\"0 0 {sheet_w:.0} {sheet_h:.0}\" style=\"background:#0b101b;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif\">"
    );
    let _ = writeln!(
        svg,
        "<defs>\
         <marker id=\"pen-arrow-red\" viewBox=\"0 0 10 10\" refX=\"8\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\"><path d=\"M 0 1 L 10 5 L 0 9 z\" fill=\"#ff3b30\" /></marker>\
         <marker id=\"pen-arrow-amber\" viewBox=\"0 0 10 10\" refX=\"8\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\"><path d=\"M 0 1 L 10 5 L 0 9 z\" fill=\"#fb923c\" /></marker>\
         </defs>"
    );

    // Header badge card
    let status_text = if pair.passed { "PASS" } else { "FAIL" };
    let status_bg = if pair.passed { "#064e3b" } else { "#7f1d1d" };
    let status_fg = if pair.passed { "#34d399" } else { "#fca5a5" };
    let status_border = if pair.passed { "#10b981" } else { "#ef4444" };

    let rep_ctx = selected
        .first()
        .map(|s| {
            format!(
                "tick {} ({:.2}s) | node: {}",
                s.frame.tick, s.frame.time_sec, s.frame.node_id
            )
        })
        .unwrap_or_else(|| format!("ticks: {} | node: none", pair.ticks_simulated));

    let pair_title = format!("{} \u{2192} {}", pair.initiator_build, pair.target_build);

    let _ = writeln!(
        svg,
        "<rect x=\"{margin_x:.1}\" y=\"14\" width=\"{:.1}\" height=\"68\" rx=\"10\" fill=\"#111827\" stroke=\"#1f2937\" stroke-width=\"1.2\" />",
        sheet_w - margin_x * 2.0
    );
    let _ = writeln!(
        svg,
        "<text x=\"36\" y=\"39\" font-size=\"16\" font-weight=\"700\" fill=\"#f8fafc\">{}  <tspan fill=\"#64748b\">|</tspan>  <tspan fill=\"#cbd5e1\">{}</tspan></text>",
        escape_xml(scene_id),
        escape_xml(&pair_title)
    );
    let _ = writeln!(
        svg,
        "<text x=\"36\" y=\"62\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"11\" fill=\"#94a3b8\">{}  |  unexp_pen={:.1}mm  squish={:.1}mm  ik_err={:.1}mm  ground_pen={:.1}mm  rom_viol={}  ang_vel={:.0}deg/s</text>",
        escape_xml(&rep_ctx),
        pair.max_unexpected_penetration_mm,
        pair.max_expected_contact_squish_mm,
        pair.max_ik_error_mm,
        pair.max_foot_ground_penetration_mm,
        pair.rom_violation_count,
        pair.max_angular_velocity_deg_s
    );

    // Actor color legend + PASS/FAIL pill
    let _ = writeln!(
        svg,
        "<circle cx=\"1040\" cy=\"34\" r=\"5\" fill=\"#22d3ee\" /><text x=\"1050\" y=\"38\" font-size=\"11\" fill=\"#cbd5e1\">A: {}</text>",
        escape_xml(&pair.initiator_build)
    );
    let _ = writeln!(
        svg,
        "<circle cx=\"1040\" cy=\"58\" r=\"5\" fill=\"#f472b6\" /><text x=\"1050\" y=\"62\" font-size=\"11\" fill=\"#cbd5e1\">B: {}</text>",
        escape_xml(&pair.target_build)
    );
    let _ = writeln!(
        svg,
        "<rect x=\"1252\" y=\"27\" width=\"72\" height=\"28\" rx=\"6\" fill=\"{status_bg}\" stroke=\"{status_border}\" stroke-width=\"1.4\" />"
    );
    let _ = writeln!(
        svg,
        "<text x=\"1288\" y=\"45\" text-anchor=\"middle\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"12\" font-weight=\"800\" fill=\"{status_fg}\">{status_text}</text>"
    );

    // Keyframe rows (1..=4), each with 4 camera-angle panels
    for row_idx in 0..rows {
        let row_y = header_h + (row_idx as f32) * row_h;
        let sf = selected.get(row_idx);

        if let Some(sf) = sf {
            let unexp_count = sf.frame.penetrations.iter().filter(|p| !p.expected).count();
            let max_depth = sf.frame.penetrations.first().map_or(0.0, |p| p.depth_mm);
            let badge_fill = if unexp_count > 0 || sf.is_critical {
                "#7f1d1d"
            } else {
                "#1e293b"
            };
            let badge_text = if unexp_count > 0 || sf.is_critical {
                "#fca5a5"
            } else {
                "#93c5fd"
            };
            let _ = writeln!(
                svg,
                "<rect x=\"{margin_x:.1}\" y=\"{row_y:.1}\" width=\"156\" height=\"20\" rx=\"4\" fill=\"{badge_fill}\" />"
            );
            let _ = writeln!(
                svg,
                "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"10\" font-weight=\"700\" fill=\"{badge_text}\">#{row_num} {badge}</text>",
                margin_x + 8.0,
                row_y + 13.5,
                row_num = row_idx + 1,
                badge = escape_xml(&sf.badge)
            );
            let _ = writeln!(
                svg,
                "<text x=\"{:.1}\" y=\"{:.1}\" font-family=\"ui-monospace, SFMono-Regular, monospace\" font-size=\"11\" fill=\"#cbd5e1\">tick {} ({:.2}s)  |  node: {}  |  overlaps={} (unexpected={}, max={:.1} mm)</text>",
                margin_x + 168.0,
                row_y + 14.0,
                sf.frame.tick,
                sf.frame.time_sec,
                escape_xml(&sf.frame.node_id),
                sf.frame.penetrations.len(),
                unexp_count,
                max_depth
            );
        } else {
            let _ = writeln!(
                svg,
                "<text x=\"{margin_x:.1}\" y=\"{:.1}\" font-size=\"11\" fill=\"#94a3b8\">No simulation keyframes captured</text>",
                row_y + 14.0
            );
        }

        let panel_y = row_y + strip_hdr_h;
        for (panel_idx, basis) in bases.iter().enumerate() {
            let panel_x = margin_x + (panel_idx as f32) * (panel_w + panel_gap);
            draw_panel(
                &mut svg,
                row_idx,
                panel_idx,
                *basis,
                sf,
                bounds,
                PanelRect {
                    x: panel_x,
                    y: panel_y,
                    w: panel_w,
                    h: panel_h,
                },
            );
        }
    }

    svg.push_str("</svg>\n");
    svg
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn workspace_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn glb_options_require_one_new_destination_and_one_matrix_pair() {
        let parse = |flags: &[&str]| {
            let mut args = vec!["pack".to_owned()];
            args.extend(flags.iter().map(|s| s.to_string()));
            parse_audit_args(&args)
        };
        assert!(parse(&[]).unwrap().glb.is_none());
        assert_eq!(parse(&["--glb", "take.glb", "--glb-pair", "5"]).unwrap().glb,
            Some((PathBuf::from("take.glb"), 5)));
        assert!(parse(&["--glb-pair", "25", "--glb", "take.glb", "--matrix", "full"]).is_ok());
        for flags in [
            &["--glb"][..], &["--glb", "take.glb"], &["--glb-pair", "5"],
            &["--glb", "take.gltf", "--glb-pair", "1"],
            &["--glb", "take.glb", "--glb-pair", "0"],
            &["--glb", "take.glb", "--glb-pair", "8"],
            &["--glb", "take.glb", "--glb-pair", "-1"],
            &["--glb", "take.glb", "--glb-pair", "a"],
            &["--glb", "take.glb", "--glb-pair", "1", "--glb-pair", "2"],
            &["--glb", "take.glb", "--glb-pair", "1", "--glb", "again.glb"],
            &["--glb", "take.glb", "--glb-pair", "1", "--out-report", "./take.glb"],
            &["--glb", "take.glb", "--glb-pair", "1", "--expect", "./take.glb"],
            &["--glb", "take.glb", "--glb-pair", "1", "--render-sheet", "./take.glb"],
        ] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn glb_rejects_unsupported_scenes_and_never_replaces_existing_files() {
        let dest = std::env::temp_dir().join(format!("backlot-audit-{}.glb", std::process::id()));
        let mut args = vec![
            workspace_root().join("templates/sample-anim-pack").display().to_string(),
            "--glb".into(), dest.display().to_string(), "--glb-pair".into(), "1".into(),
        ];
        for _ in 0..2 {
            let result = execute_audit(&parse_audit_args(&args).unwrap());
            assert_eq!(result.audit_report.total_pairs, 0);
            assert!(!dest.exists());
            args.extend(["--scene".to_owned(), "cqc_wall_pin".to_owned()]);
        }
        write_glb(&dest, b"original").unwrap();
        assert!(parse_audit_args(&args).is_err());
        assert!(write_glb(&dest, b"replacement").is_err());
        assert_eq!(fs::read(&dest).unwrap(), b"original");
        fs::remove_file(dest).unwrap();
    }

    #[test]
    fn entry_ablation_warns_when_ignored_and_cannot_pass() {
        let args = [
            workspace_root().join("templates/sample-anim-pack").display().to_string(),
            "--scene".into(), "cqc_wall_pin".into(), "--entry-ablation".into(), "uniform".into(),
        ];
        let exec = execute_audit(&parse_audit_args(&args).unwrap());
        assert!(!exec.diagnostics.ok);
        assert!(!exec.audit_report.passed);
        assert_eq!(exec.audit_report.passed_pairs, 0);
        assert_eq!(exec.audit_report.scenes[0].entry_ablation, None);
        assert!(exec.diagnostics.diagnostics.iter().any(|d| {
            d.severity == Severity::Warning && d.message.contains("Ignored --entry-ablation")
        }));
        assert_eq!(serde_json::to_value(exec.audit_report).unwrap()["entry_ablation"], "uniform");
    }

    #[test]
    fn entry_ablation_is_explicit_and_exclusive() {
        use backlot_stage::contact_diagnostics::EntryAblation;
        let parse = |flags: &[&str]| {
            let mut args = vec!["pack".to_owned()];
            args.extend(flags.iter().map(|s| s.to_string()));
            parse_audit_args(&args)
        };
        assert_eq!(parse(&[]).unwrap().entry_ablation, None);
        for (name, mode) in [
            ("off", EntryAblation::Off),
            ("advance", EntryAblation::Advance),
            ("uniform", EntryAblation::Uniform),
        ] {
            assert_eq!(parse(&["--entry-ablation", name]).unwrap().entry_ablation, Some(mode));
        }
        assert!(parse(&["--entry-ablation"]).is_err());
        assert!(parse(&["--entry-ablation", "unknown"]).is_err());
        assert!(parse(&["--entry-ablation", "off", "--entry-ablation", "advance"]).is_err());
    }

    #[test]
    fn metrics_only_requires_a_report_and_excludes_traces() {
        let parse = |flags: &[&str]| {
            let mut args = vec!["pack".to_owned()];
            args.extend(flags.iter().map(|s| s.to_string()));
            parse_audit_args(&args)
        };
        assert!(!parse(&["--out-report", "full.json"]).unwrap().metrics_only);
        for flags in [
            &["--metrics-only"][..],
            &["--out-report", "--metrics-only"],
            &["--out-report", "a.json", "--metrics-only", "--metrics-only"],
            &["--contact-trace", "--metrics-only", "--out-report", "a.json"],
            &["--metrics-only", "--out-report", "a.json", "--review", "./a.json"],
        ] {
            assert!(parse(flags).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn metrics_only_keeps_the_full_take_for_other_outputs() {
        let dir = std::env::temp_dir().join(format!("backlot-metrics-{}", std::process::id()));
        let json = dir.join("metrics.json");
        let html = dir.join("review.html");
        let mut opts = parse_audit_args(&[
            workspace_root().join("templates/sample-anim-pack").display().to_string(),
            "--scene".into(), "cqc_wall_pin".into(),
            "--fps".into(), "30".into(),
            "--metrics-only".into(),
            "--out-report".into(), json.display().to_string(),
            "--review".into(), html.display().to_string(),
            "--render-sheet".into(), dir.join("sheets").display().to_string(),
        ]).unwrap();
        let exec = execute_audit(&opts);
        let mut report = exec.audit_report;
        assert_eq!(exec.exported_sheets.len(), report.total_pairs);
        let page = fs::read_to_string(html).unwrap();
        let payload = page.split_once(r#"<script id="data" type="application/json">"#).unwrap().1;
        let data: serde_json::Value = serde_json::from_str(payload.split_once("</script>").unwrap().0).unwrap();
        let frames = data["scenes"][0]["pairs"][0]["frames"].as_array().unwrap();
        assert_eq!(frames.len(), report.scenes[0].pairs[0].keyframes.len());
        assert_eq!(frames[0]["actors"].as_array().unwrap().len(), 2);
        let mut compact: serde_json::Value = serde_json::from_slice(&fs::read(json).unwrap()).unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(compact["keyframes_omitted"], true);
        assert_eq!(compact["fps"], 30);
        compact.as_object_mut().unwrap().remove("keyframes_omitted");
        compact.as_object_mut().unwrap().remove("fps");
        // Keep one pose per pair to exercise the default serializer cheaply.
        for pair in &mut report.scenes[0].pairs {
            assert!(!pair.keyframes.is_empty());
            pair.keyframes.truncate(1);
        }
        opts.metrics_only = false;
        let default = report_json(&mut report, &opts).unwrap();
        assert_eq!(default, serde_json::to_string_pretty(&report).unwrap());
        let mut expected: serde_json::Value = serde_json::from_str(&default).unwrap();
        for pair in expected["scenes"][0]["pairs"].as_array_mut().unwrap() {
            pair["keyframes"] = serde_json::json!([]);
        }
        assert_eq!(compact, expected);
    }

    #[test]
    fn audit_args_accept_no_color_flag_like_lint() {
        let args: Vec<String> = ["some/pack", "--matrix", "fast", "--no-color"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let opts = parse_audit_args(&args).expect("--no-color must be accepted by audit");
        assert_eq!(opts.target, PathBuf::from("some/pack"));
        assert!(matches!(opts.matrix, AuditMatrixMode::Fast));

        let before: Vec<String> = ["--no-color", "some/pack"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let opts = parse_audit_args(&before).expect("leading --no-color must be accepted");
        assert_eq!(opts.target, PathBuf::from("some/pack"));

        let bogus: Vec<String> = ["some/pack", "--no-colour"]
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        assert!(parse_audit_args(&bogus).is_err(), "unknown flags must still be rejected");
    }

    #[test]
    fn audit_args_stage1_ik_flag_is_opt_in() {
        let to_args = |v: &[&str]| v.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let opts = parse_audit_args(&to_args(&["some/pack"])).expect("plain audit args");
        assert!(!opts.stage1_ik_layer, "stage-1 IK mode must be off by default");
        assert!(!opts.canonical_pelvis);
        assert!(!opts.blend_clearance);
        let opts = parse_audit_args(&to_args(&["--stage1-ik", "some/pack", "--matrix", "full"]))
            .expect("--stage1-ik must be accepted");
        assert!(opts.stage1_ik_layer);
        assert!(!opts.canonical_pelvis);
        assert!(!opts.blend_clearance);
        assert_eq!(opts.target, PathBuf::from("some/pack"));
        assert!(matches!(opts.matrix, AuditMatrixMode::Full));
        assert!(AUDIT_USAGE.contains("--stage1-ik"));
    }

    #[test]
    fn canonical_pelvis_requires_stage1_ik_and_cannot_repeat() {
        let parse = |flags: &[&str]| {
            let mut args = vec!["some/pack".to_owned()];
            args.extend(flags.iter().map(|flag| flag.to_string()));
            parse_audit_args(&args)
        };
        let err = parse(&["--canonical-pelvis"]).unwrap_err();
        assert!(err.message.contains("requires `--stage1-ik`"));
        let err = parse(&["--stage1-ik", "--canonical-pelvis", "--canonical-pelvis"]).unwrap_err();
        assert!(err.message.contains("duplicate"));
        for flags in [
            ["--canonical-pelvis", "--stage1-ik"],
            ["--stage1-ik", "--canonical-pelvis"],
        ] {
            let opts = parse(&flags).unwrap();
            assert!(opts.stage1_ik_layer && opts.canonical_pelvis);
        }
        assert!(AUDIT_USAGE.contains("--canonical-pelvis"));
    }

    #[test]
    fn blend_clearance_requires_stage1_ik_and_cannot_repeat() {
        let parse = |flags: &[&str]| {
            let mut args = vec!["some/pack".to_owned()];
            args.extend(flags.iter().map(|flag| flag.to_string()));
            parse_audit_args(&args)
        };
        let err = parse(&["--blend-clearance"]).unwrap_err();
        assert_eq!(err.field.as_deref(), Some("--blend-clearance"));
        assert!(err.message.contains("requires `--stage1-ik`"));
        let err = parse(&["--stage1-ik", "--blend-clearance", "--blend-clearance"]).unwrap_err();
        assert!(err.message.contains("duplicate"));
        let opts = parse(&["--blend-clearance", "--stage1-ik"]).unwrap();
        assert!(opts.blend_clearance && opts.stage1_ik_layer && !opts.canonical_pelvis);
        assert!(AUDIT_USAGE.contains("--blend-clearance"));
    }

    #[test]
    fn blend_clearance_labels_report_and_scenes_alongside_canonical_pelvis() {
        let pack = workspace_root().join("templates/sample-anim-pack");
        let opts = parse_audit_args(&[
            pack.display().to_string(),
            "--stage1-ik".into(),
            "--canonical-pelvis".into(),
            "--blend-clearance".into(),
        ])
        .unwrap();
        let exec = execute_audit(&opts);
        assert!(!exec.audit_report.scenes.is_empty());
        let json = serde_json::to_value(&exec.audit_report).unwrap();
        for item in std::iter::once(&json).chain(json["scenes"].as_array().unwrap()) {
            assert_eq!(item["blend_clearance"], true);
            assert_eq!(item["canonical_pelvis"], true);
            assert_eq!(item["stage1_ik_layer"], true);
        }
    }

    #[test]
    fn canonical_pelvis_holds_tonic_feet_during_blend_in_and_labels_the_report() {
        let pack = workspace_root()
            .join("showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let opts = parse_audit_args(&[
            pack.display().to_string(),
            "--scene".into(),
            "tonic_care_feed".into(),
            "--matrix".into(),
            "fast".into(),
            "--stage1-ik".into(),
            "--canonical-pelvis".into(),
        ])
        .unwrap();
        let exec = execute_audit(&opts);
        let report = &exec.audit_report;
        assert_eq!(report.total_pairs, 7);
        assert_eq!(report.scenes.len(), 1);
        // Keep this test about planted feet. The audit still reports independent
        // grip and chest collisions on extreme body pairs.
        for pair in &report.scenes[0].pairs {
            assert!(pair.ticks_simulated > 48);
            assert!(pair.max_foot_ground_penetration_mm <= report.budgets.max_foot_ground_penetration_mm,
                "{} -> {} penetrated the ground by {} mm",
                pair.initiator_build, pair.target_build, pair.max_foot_ground_penetration_mm);
        }
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["canonical_pelvis"], true);
        assert_eq!(json["scenes"][0]["canonical_pelvis"], true);
    }

    #[test]
    fn audit_sample_anim_pack_fast_produces_valid_report_and_contact_sheets() {
        let pack_dir = workspace_root().join("templates/sample-anim-pack");
        let tmp_dir =
            std::env::temp_dir().join(format!("backlot_audit_cli_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_dir);
        let report_path = tmp_dir.join("audit_report.json");
        let sheets_dir = tmp_dir.join("sheets");

        let opts = AuditCliOptions {
            fps: 60,
            expect: None,
            review: None,
            glb: None,
            contact_trace: false,
            entry_ablation: None,
            metrics_only: false,
            target: pack_dir,
            scene: None,
            matrix: AuditMatrixMode::Fast,
            profile: AuditSceneProfile::Auto,
            out_report: Some(report_path.clone()),
            render_sheet: Some(sheets_dir.clone()),
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        };

        let exec = execute_audit(&opts);
        assert_eq!(exec.audit_report.mode, AuditMatrixMode::Fast);
        assert_eq!(exec.audit_report.total_scenes, 2);
        assert_eq!(exec.audit_report.total_pairs, 14);
        assert!(report_path.is_file(), "expected JSON report at {report_path:?}");
        assert_eq!(exec.exported_sheets.len(), 14);

        let parsed_json: AuditReport =
            serde_json::from_str(&fs::read_to_string(&report_path).unwrap()).unwrap();
        assert!(!parsed_json.canonical_pelvis);
        assert!(!parsed_json.blend_clearance);
        assert_eq!(parsed_json.total_scenes, 2);
        assert_eq!(parsed_json.total_pairs, 14);

        for scene in &exec.audit_report.scenes {
            for pair in &scene.pairs {
                let svg = render_contact_sheet_svg(&scene.scene_id, pair);
                assert!(svg.contains("<svg"), "SVG missing <svg root");
                assert!(svg.contains("</svg>"), "SVG missing closing </svg>");
                assert!(svg.contains("Side"), "SVG missing Side angle label");
                assert!(svg.contains("Front"), "SVG missing Front angle label");
                assert!(svg.contains("Top-Down"), "SVG missing Top-Down angle label");
                assert!(svg.contains("Isometric"), "SVG missing Isometric angle label");
            }
        }

        for sheet_path in &exec.exported_sheets {
            let content = fs::read_to_string(sheet_path).unwrap();
            assert!(content.contains("<svg"));
            assert!(content.contains("Side"));
            assert!(content.contains("Front"));
            assert!(content.contains("Top-Down"));
            assert!(content.contains("Isometric"));
        }

        assert!(exec
            .diagnostics
            .diagnostics
            .iter()
            .any(|d| d.code == "I1000"));
        assert!(exec
            .diagnostics
            .diagnostics
            .iter()
            .any(|d| d.code == "I1001"));
        assert_eq!(
            exec.diagnostics
                .diagnostics
                .iter()
                .filter(|d| d.code == "I1002")
                .count(),
            14
        );

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn audit_cli_parses_flags_and_filters_single_scene() {
        let pack_manifest = workspace_root().join("templates/sample-anim-pack/manifest.toml");
        let args = vec![
            pack_manifest.display().to_string(),
            "--scene".into(),
            "cqc_wall_pin".into(),
            "--matrix".into(),
            "fast".into(),
            "--profile".into(),
            "grapple".into(),
            "--format".into(),
            "json".into(),
        ];
        let opts = parse_audit_args(&args).unwrap();
        assert_eq!(opts.scene.as_deref(), Some("cqc_wall_pin"));
        assert_eq!(opts.matrix, AuditMatrixMode::Fast);
        assert_eq!(opts.profile, AuditSceneProfile::Grapple);

        let exec = execute_audit(&opts);
        assert_eq!(exec.audit_report.total_scenes, 1);
        assert_eq!(exec.audit_report.scenes[0].scene_id, "cqc_wall_pin");
        assert_eq!(exec.audit_report.scenes[0].profile, AuditSceneProfile::Grapple);
        assert_eq!(exec.audit_report.total_pairs, 7);
    }

    #[test]
    fn audit_loads_bclip_from_assets_clips_dir_and_emits_e1001_e1007() {
        use backlot_bridge::bones::SKEL_SPINE3;
        use backlot_stage::{
            bclip::{fnv1a_64, BCLIP_VERSION},
            Bclip, BclipFlags, BclipHeader, BclipTrack,
        };

        let tmp = std::env::temp_dir().join(format!(
            "backlot_audit_bclip_diag_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let clean_dir = tmp.join("clean_pack");
        let bad_dir = tmp.join("bad_pack");
        fs::create_dir_all(&clean_dir).unwrap();
        fs::create_dir_all(bad_dir.join("custom_clips")).unwrap();

        fs::write(
            clean_dir.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.clean-standoff"
name = "Clean Standoff"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "standoff_idle"
display_name = "Standoff Idle"
entry_node = "idle"
[scenes.approach]
capture_radius_m = 0.85

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "idle"
duration_sec = 0.6
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@clean"
  anim_clip = "idle_a"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let clean_exec = execute_audit(&AuditCliOptions {
            fps: 60,
            expect: None,
            review: None,
            glb: None,
            contact_trace: false,
            entry_ablation: None,
            metrics_only: false,
            target: clean_dir,
            scene: None,
            matrix: AuditMatrixMode::Fast,
            profile: AuditSceneProfile::Auto,
            out_report: None,
            render_sheet: None,
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        });
        assert!(
            clean_exec.audit_report.passed,
            "clean standoff should pass: {:?}",
            clean_exec.diagnostics
        );
        assert!(clean_exec.diagnostics.ok, "clean standoff should emit zero errors");

        fs::write(
            bad_dir.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.bad-loop"
name = "Bad Loop"
version = "1.0.0"

[assets]
clips_dir = "custom_clips"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "bad_loop_scene"
display_name = "Bad Loop"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.45

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
looping = true
contact_anchor = { source_role = "initiator", target_role = "target", kind = "pelvis_to_pelvis", offset_local = [0.0, 0.30, 0.0] }
  [[scenes.nodes.clips]]
  role = "initiator"
  bone_mask = "full"
  bclip_path = "custom_clips/bad.bclip"
"#,
        )
        .unwrap();

        let angle_half = std::f32::consts::FRAC_PI_4;
        let bad_clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps: 30,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 500,
                clip_id_hash: fnv1a_64(b"bad"),
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_SPINE3,
                translations: None,
                rotations: Some(vec![
                    [0.0, 0.0, 0.0, 1.0],
                    [angle_half.sin(), 0.0, 0.0, angle_half.cos()],
                ]),
            }],
            root_motion: None,
            markers: vec![],
        };
        fs::write(bad_dir.join("custom_clips/bad.bclip"), bad_clip.to_bytes()).unwrap();

        let bad_exec = execute_audit(&AuditCliOptions {
            fps: 60,
            expect: None,
            review: None,
            glb: None,
            contact_trace: false,
            entry_ablation: None,
            metrics_only: false,
            target: bad_dir,
            scene: None,
            matrix: AuditMatrixMode::Fast,
            profile: AuditSceneProfile::Auto,
            out_report: None,
            render_sheet: None,
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        });
        assert!(!bad_exec.audit_report.passed);
        assert_eq!(bad_exec.audit_report.total_scenes, 1);
        assert!(!bad_exec.diagnostics.ok);

        let codes: BTreeSet<&str> = bad_exec
            .diagnostics
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect();
        assert!(codes.contains("E1001"), "expected E1001 in {codes:?}");
        assert!(codes.contains("E1007"), "expected E1007 in {codes:?}");

        let svg = render_contact_sheet_svg(
            &bad_exec.audit_report.scenes[0].scene_id,
            &bad_exec.audit_report.scenes[0].pairs[0],
        );
        assert!(svg.contains("#ff3b30"), "expected bright red penetration witness");
        assert!(svg.contains("mm"), "expected mm depth label in SVG");

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn audit_diagnostics_cover_e1002_through_e1007_and_empty_svg_fallback() {
        let scene = AuditSceneResult {
            entry_ablation: None,
            pack_id: "acme.test".into(),
            scene_id: "diag_check".into(),
            profile: AuditSceneProfile::Grapple,
            passed: false,
            total_pairs: 1,
            passed_pairs: 0,
            worst_unexpected_penetration_mm: 22.0,
            worst_expected_contact_squish_mm: 55.0,
            worst_hovering_pin_gap_mm: 80.0,
            worst_foot_ground_penetration_mm: 12.0,
            worst_ik_error_mm: 50.0,
            worst_angular_velocity_deg_s: 900.0,
            worst_loop_seam_deg: 45.0,
            worst_foot_skate_mm_s: 120.0,
            total_pole_flips: 2,
            total_rom_violations: 1,
            pairs: vec![],
            min_hand_to_entry_clearance_mm: None,
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        };
        let pair = AuditPairResult {
            solved_take: Vec::new(),
            paired_fit: None,
            motion_checks: Vec::new(),
            contact_trace: None,
            initiator_build: "5'0\" Skinny".into(),
            target_build: "5'11\" Heavy".into(),
            passed: false,
            ticks_simulated: 120,
            max_unexpected_penetration_mm: 22.0,
            max_expected_contact_squish_mm: 55.0,
            max_hovering_pin_gap_mm: 80.0,
            max_foot_ground_penetration_mm: 12.0,
            max_ik_error_mm: 50.0,
            judged_ik_pin_samples: 1,
            pole_flips: 2,
            max_angular_velocity_deg_s: 900.0,
            max_loop_seam_deg: 45.0,
            max_loop_seam_mm: 30.0,
            max_foot_skate_mm_s: 120.0,
            rom_violations: vec![RomViolation {
                tick: 42,
                role: "initiator".into(),
                joint: "left_elbow".into(),
                angle_deg: 168.0,
                min_deg: 0.0,
                max_deg: 155.0,
            }],
            rom_violation_count: 1,
            flagged_ticks: vec![],
            keyframes: vec![],
            issues: vec![],
            min_hand_to_entry_clearance_mm: None,
            hand_clearance_depth_clamped: false,
        };

        let mut report = DiagnosticReport::new("audit");
        emit_pair_diagnostics(&scene, &pair, &AuditBudgets::default(), &mut report);
        assert!(!report.ok);
        for code in ["E1001", "E1002", "E1003", "E1004", "E1005", "E1006", "E1007"] {
            assert!(
                report.diagnostics.iter().any(|d| d.code == code),
                "missing diagnostic {code}"
            );
        }

        let empty_svg = render_contact_sheet_svg(&scene.scene_id, &pair);
        assert!(empty_svg.contains("<svg"));
        assert!(empty_svg.contains("Side"));
        assert!(empty_svg.contains("Front"));
        assert!(empty_svg.contains("Top-Down"));
        assert!(empty_svg.contains("Isometric"));
        assert!(empty_svg.contains("FAIL"));
    }

    #[test]
    fn execute_audit_emits_e1008_for_prop_radius_and_offset_conflicts() {
        let tmp = std::env::temp_dir().join(format!(
            "backlot_audit_prop_contract_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        fs::write(
            tmp.join("manifest.toml"),
            r#"
schema_version = 1
[pack]
id = "acme.prop-conflict"
name = "Prop Conflict"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.001, 0.109]
entry_radius_m = 0.022
offset_local = [0.02, -0.04, 0.03]

[[scenes]]
id = "prop_scene"
display_name = "Prop Scene"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@prop"
  anim_clip = "hold"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let exec = execute_audit(&AuditCliOptions {
            fps: 60,
            expect: None,
            review: None,
            glb: None,
            contact_trace: false,
            entry_ablation: None,
            metrics_only: false,
            target: tmp.clone(),
            scene: None,
            matrix: AuditMatrixMode::Fast,
            profile: AuditSceneProfile::Auto,
            out_report: None,
            render_sheet: None,
            stage1_ik_layer: false,
            canonical_pelvis: false,
            blend_clearance: false,
        });
        assert!(!exec.diagnostics.ok);
        assert!(!exec.audit_report.passed);
        assert!(
            exec.diagnostics
                .diagnostics
                .iter()
                .filter(|d| d.code == "E1008")
                .count()
                >= 2,
            "expected E1008 diagnostics for both radius mismatch and manual offset_local, got {:?}",
            exec.diagnostics.diagnostics
        );

        let _ = fs::remove_dir_all(&tmp);
    }
}
