mod audit_cli;
mod conformance;
mod diagnostics;
mod sdk_tools;
mod studio;

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter},
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_cast::{
    load_sidecar, save_sidecar_atomic, ActorSim, CustomMeterState, SimProposal,
};
use diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};
use backlot_bridge::{
    bone_id_to_name, diff_traces, hash_canonical_str, GameBridge, MockBridge, SceneCommand,
    SkeletonMetrics, StampedCommand, TraceRecorder, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    lint_manifest, load_packs_from_dir, parse_manifest_toml, parse_manifest_toml_with_base_dir,
    solve_pair_alignment_probe, AlignmentProbeReport, Bclip, LintSeverity, ManifestManager,
    SceneRunner,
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

fn cmd_lint(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("lint");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--") && a.as_str() != "json" && a.as_str() != "human");

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0002".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli lint <manifest.toml | pack_dir> [--format human|json]".into(),
            hint: Some("Try `backlot-cli lint templates/sample-anim-pack`.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let mut path = PathBuf::from(target);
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

    let content = match fs::read_to_string(&path) {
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

    let manifest = match parse_manifest_toml_with_base_dir(
        &content,
        path.parent().unwrap_or_else(|| Path::new(".")),
    ) {
        Ok(m) => m,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0200".into(),
                severity: Severity::Error,
                path: Some(path_str),
                field: None,
                message: e.to_string(),
                hint: Some("Check TOML syntax and ensure all keys match `schemas/manifest.schema.json`.".into()),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let issues = lint_manifest(&manifest);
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
            report.push(Diagnostic {
                code: issue.code.into(),
                severity: match issue.severity {
                    LintSeverity::Error => Severity::Error,
                    LintSeverity::Warning => Severity::Warning,
                },
                path: Some(path_str.clone()),
                field: Some(issue.field),
                message: issue.message,
                hint: issue.hint,
            });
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
        fs::create_dir_all(sdk_dir.join("tools/blender"))?;
        let _ = copy_if_exists(
            &repo_root.join("include/plugin_sdk.h"),
            &sdk_dir.join("include/plugin_sdk.h"),
        )?;
        let _ = copy_if_exists(
            &repo_root.join("include/backlot_menu.h"),
            &sdk_dir.join("include/backlot_menu.h"),
        )?;
        let _ = copy_if_exists(
            &repo_root.join("schemas/manifest.schema.json"),
            &sdk_dir.join("schemas/manifest.schema.json"),
        )?;
        let _ = copy_if_exists(
            &repo_root.join("tools/blender/backlot_export.py"),
            &sdk_dir.join("tools/blender/backlot_export.py"),
        )?;
        fs::write(
            sdk_dir.join("README.txt"),
            format!("Backlot Creator SDK v{version}\nIncludes C-ABI headers, schema, and Blender exporter.\n"),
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let format = parse_format(&args);

    match args.first().map(String::as_str) {
        Some("lint") => cmd_lint(&args[1..], format),
        Some("audit") => audit_cli::cmd_audit(&args[1..], format),
        Some("ik-probe") => cmd_ik_probe(&args[1..], format),
        Some("sim") => cmd_sim(&args[1..], format),
        Some("inspect-save") => cmd_inspect_save(&args[1..], format),
        Some("inspect-clip") => cmd_inspect_clip(&args[1..], format),
        Some("inject") => cmd_inject(&args[1..], format),
        Some("package") => cmd_package(&args[1..], format),
        Some("diff") => cmd_diff(&args[1..], format),
        Some("smoke-mock") => cmd_smoke_mock(&args[1..], format),
        Some("abi-check") => conformance::cmd_abi_check(&args[1..], format),
        Some("conformance") => conformance::cmd_conformance(&args[1..], format),
        Some("addresslib") => cmd_addresslib(&args[1..], format),
        Some("auto-sig") => cmd_auto_sig(&args[1..], format),
        Some("scan-pattern") => cmd_scan_pattern(&args[1..], format),
        Some("dump-anchors") => cmd_dump_anchors(&args[1..], format),
        Some("profile") => cmd_profile(&args[1..], format),
        Some("doctor") => cmd_doctor(&args[1..], format),
        Some("export-docs") => sdk_tools::cmd_export_docs(&args[1..], format),
        Some("new") => sdk_tools::cmd_new(&args[1..], format),
        Some("test") => sdk_tools::cmd_test(&args[1..], format),
        Some("studio") => studio::cmd_studio(&args[1..]),
        _ => {
            let mut report = DiagnosticReport::new("help");
            report.push(Diagnostic {
                code: "I0000".into(),
                severity: Severity::Info,
                path: None,
                field: None,
                message: "subcommands: studio, audit, doctor, export-docs, new, test, lint, ik-probe, sim, inspect-save, inspect-clip, inject, package, smoke-mock, diff, abi-check, conformance, addresslib, auto-sig, scan-pattern, dump-anchors, profile".into(),
                hint: Some("Run `backlot-cli studio` to open the live browser visualizer, or pass `--format json` on any CLI command.".into()),
            });
            println!("{}", report.render(format));
            ExitCode::SUCCESS
        }
    }
}

fn parse_hex_or_dec_u32(s: &str) -> Option<u32> {
    let trimmed = s.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u32>().ok()
    }
}

fn cmd_auto_sig(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("auto-sig");
    let positional: Vec<&str> = args
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| {
            if a.starts_with("--") || a == "json" || a == "human" {
                return None;
            }
            if idx > 0
                && matches!(
                    args[idx - 1].as_str(),
                    "--symbol" | "--min-len" | "--max-len" | "--out-blal" | "--format"
                )
            {
                return None;
            }
            Some(a.as_str())
        })
        .collect();

    if positional.len() < 2 {
        report.push(Diagnostic {
            code: "E0960".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli auto-sig <pe_dump.bin> <rva_hex> [--symbol <name>] [--min-len 12] [--max-len 48] [--out-blal <path>] [--format human|json]".into(),
            hint: Some("Dump a mapped PE via TriggerDump::PeImage (logs/pe_image.bin), then pass an RVA such as 0xe717f8.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let pe_path = PathBuf::from(positional[0]);
    let Some(rva) = parse_hex_or_dec_u32(positional[1]) else {
        report.push(Diagnostic {
            code: "E0961".into(),
            severity: Severity::Error,
            path: Some(pe_path.display().to_string()),
            field: Some("rva".into()),
            message: format!("invalid RVA `{}` (expected hex like 0xe717f8 or decimal)", positional[1]),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let symbol = flag_value(args, "--symbol")
        .map(str::to_string)
        .unwrap_or_else(|| format!("sym_0x{rva:x}"));
    let min_len: usize = flag_value(args, "--min-len")
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    let max_len: usize = flag_value(args, "--max-len")
        .and_then(|s| s.parse().ok())
        .unwrap_or(48);
    let out_blal = flag_value(args, "--out-blal").map(PathBuf::from);
    let is_mapped = !args.iter().any(|a| a == "--disk");

    let bytes = match fs::read(&pe_path) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0962".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to read PE image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let pe = match backlot_scan::PeImageView::parse(&bytes, is_mapped) {
        Ok(v) => v,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0963".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to parse PE32+ image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    match backlot_scan::synthesize_unique_aob(&pe, rva, min_len, max_len) {
        Ok(pattern) => {
            let sym_id = backlot_bridge::joaat(&symbol) as u64;
            report.push(Diagnostic {
                code: "I0960".into(),
                severity: Severity::Info,
                path: Some(pe_path.display().to_string()),
                field: Some(symbol.clone()),
                message: format!(
                    "symbol={symbol} id=0x{sym_id:x} rva=0x{rva:x} timestamp=0x{:x} pattern=\"{pattern}\"",
                    pe.time_date_stamp
                ),
                hint: None,
            });
            if let Some(blal_path) = out_blal {
                let default_header = || backlot_scan::AddressLibHeader {
                    game_id: flag_value(args, "--game-id")
                        .unwrap_or("rdr2_testbed")
                        .to_string(),
                    build_version: format!("0x{:x}", pe.time_date_stamp),
                    pe_timestamp: pe.time_date_stamp,
                    module_name: pe_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("RDR2.exe")
                        .to_string(),
                };
                let mut lib = if blal_path.is_file() {
                    fs::read(&blal_path)
                        .ok()
                        .and_then(|b| backlot_scan::AddressLib::from_bytes(&b).ok())
                        .unwrap_or_else(|| backlot_scan::AddressLib::new(default_header()))
                } else {
                    backlot_scan::AddressLib::new(default_header())
                };
                lib.insert(sym_id, rva as u64, Some(symbol.clone()));
                match backlot_bridge::write_file_atomic(&blal_path, &lib.to_bytes()) {
                    Ok(()) => report.push(Diagnostic {
                        code: "I0961".into(),
                        severity: Severity::Info,
                        path: Some(blal_path.display().to_string()),
                        field: Some("addresslib".into()),
                        message: format!(
                            "wrote BLAL with {} entry(s) (timestamp=0x{:x})",
                            lib.entries.len(),
                            lib.header.pe_timestamp
                        ),
                        hint: None,
                    }),
                    Err(e) => {
                        report.push(Diagnostic {
                            code: "E0964".into(),
                            severity: Severity::Error,
                            path: Some(blal_path.display().to_string()),
                            field: Some("addresslib".into()),
                            message: format!("failed to write BLAL: {e}"),
                            hint: None,
                        });
                        println!("{}", report.render(format));
                        return ExitCode::FAILURE;
                    }
                }
            }
            println!("{}", report.render(format));
            ExitCode::SUCCESS
        }
        Err(e) => {
            report.push(Diagnostic {
                code: "E0965".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: Some(symbol),
                message: format!("failed to synthesize unique AoB at 0x{rva:x}: {e}"),
                hint: Some("Try increasing --max-len (up to 96) or choosing a nearby instruction RVA.".into()),
            });
            println!("{}", report.render(format));
            ExitCode::FAILURE
        }
    }
}

fn parse_rip_target_spec(raw: &str) -> Option<(usize, usize)> {
    let (a, b) = raw.split_once(':')?;
    let disp_off: usize = a.trim().parse().ok()?;
    let instr_len: usize = b.trim().parse().ok()?;
    (disp_off + 4 <= instr_len).then_some((disp_off, instr_len))
}

fn cmd_scan_pattern(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("scan-pattern");
    let positional: Vec<&str> = args
        .iter()
        .enumerate()
        .filter_map(|(idx, a)| {
            if a.starts_with("--") || a == "json" || a == "human" {
                return None;
            }
            if idx > 0
                && matches!(
                    args[idx - 1].as_str(),
                    "--symbol" | "--rip-target" | "--out-blal" | "--game-id" | "--format"
                )
            {
                return None;
            }
            Some(a.as_str())
        })
        .collect();

    if positional.len() < 2 {
        report.push(Diagnostic {
            code: "E0980".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli scan-pattern <pe_dump.bin> \"<IDA AoB>\" [--rip-target <disp_off>:<instr_len>] [--symbol <name>] [--out-blal <path>] [--game-id <id>]".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let pe_path = PathBuf::from(positional[0]);
    let pat_str = positional[1];
    let is_mapped = !args.iter().any(|a| a == "--disk");
    let rip_spec = flag_value(args, "--rip-target").and_then(parse_rip_target_spec);
    let out_blal = flag_value(args, "--out-blal").map(PathBuf::from);
    let symbol = flag_value(args, "--symbol")
        .map(str::to_string)
        .unwrap_or_else(|| "scanned_symbol".into());

    let pat = match backlot_scan::AobPattern::parse(pat_str) {
        Ok(p) => p,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0981".into(),
                severity: Severity::Error,
                path: None,
                field: Some("pattern".into()),
                message: format!("invalid AoB pattern: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    let bytes = match fs::read(&pe_path) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0982".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to read PE image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    let pe = match backlot_scan::PeImageView::parse(&bytes, is_mapped) {
        Ok(v) => v,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0983".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to parse PE32+ image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let mut matches: Vec<u32> = Vec::new();
    for sec in &pe.sections {
        if !sec.is_executable() {
            continue;
        }
        if let Some((base_rva, slice)) = pe.section_slice(sec) {
            for off in backlot_scan::find_all_fast(&pat, slice) {
                matches.push(base_rva + off as u32);
            }
        }
    }

    if matches.len() != 1 {
        report.push(Diagnostic {
            code: "E0984".into(),
            severity: Severity::Error,
            path: Some(pe_path.display().to_string()),
            field: Some(symbol),
            message: format!(
                "expected unique match, found {} hit(s): [{}]",
                matches.len(),
                matches
                    .iter()
                    .take(8)
                    .map(|r| format!("0x{r:x}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let match_rva = matches[0];
    let resolved_rva = if let Some((disp_off, instr_len)) = rip_spec {
        let Some(off) = pe.rva_to_offset(match_rva) else {
            report.push(Diagnostic {
                code: "E0985".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: Some("rip_target".into()),
                message: format!("match RVA 0x{match_rva:x} out of bounds"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        };
        match backlot_scan::resolve_rel32(&bytes, off, disp_off, instr_len) {
            Ok(target_off) => pe.offset_to_rva(target_off).unwrap_or(match_rva),
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0986".into(),
                    severity: Severity::Error,
                    path: Some(pe_path.display().to_string()),
                    field: Some("rip_target".into()),
                    message: format!("failed to resolve RIP target at 0x{match_rva:x}: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
    } else {
        match_rva
    };

    let sym_id = backlot_bridge::joaat(&symbol) as u64;
    report.push(Diagnostic {
        code: "I0980".into(),
        severity: Severity::Info,
        path: Some(pe_path.display().to_string()),
        field: Some(symbol.clone()),
        message: format!(
            "symbol={symbol} id=0x{sym_id:x} match_rva=0x{match_rva:x} resolved_rva=0x{resolved_rva:x} timestamp=0x{:x}",
            pe.time_date_stamp
        ),
        hint: None,
    });

    if let Some(blal_path) = out_blal {
        let default_header = || backlot_scan::AddressLibHeader {
            game_id: flag_value(args, "--game-id")
                .unwrap_or("rdr2_testbed")
                .to_string(),
            build_version: format!("0x{:x}", pe.time_date_stamp),
            pe_timestamp: pe.time_date_stamp,
            module_name: pe_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("RDR2.exe")
                .to_string(),
        };
        let mut lib = if blal_path.is_file() {
            fs::read(&blal_path)
                .ok()
                .and_then(|b| backlot_scan::AddressLib::from_bytes(&b).ok())
                .unwrap_or_else(|| backlot_scan::AddressLib::new(default_header()))
        } else {
            backlot_scan::AddressLib::new(default_header())
        };
        lib.insert(sym_id, resolved_rva as u64, Some(symbol));
        if let Err(e) = backlot_bridge::write_file_atomic(&blal_path, &lib.to_bytes()) {
            report.push(Diagnostic {
                code: "E0987".into(),
                severity: Severity::Error,
                path: Some(blal_path.display().to_string()),
                field: Some("addresslib".into()),
                message: format!("failed to write BLAL: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
        report.push(Diagnostic {
            code: "I0981".into(),
            severity: Severity::Info,
            path: Some(blal_path.display().to_string()),
            field: Some("addresslib".into()),
            message: format!("wrote BLAL with {} entry(s)", lib.entries.len()),
            hint: None,
        });
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

fn cmd_dump_anchors(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("dump-anchors");
    let target = args.iter().enumerate().find_map(|(idx, a)| {
        if a.starts_with("--") || a == "json" || a == "human" {
            return None;
        }
        if idx > 0
            && matches!(
                args[idx - 1].as_str(),
                "--query" | "--out" | "--max-hits" | "--max-xrefs" | "--format"
            )
        {
            return None;
        }
        Some(a.as_str())
    });

    let Some(target) = target else {
        report.push(Diagnostic {
            code: "E0970".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: "usage: backlot-cli dump-anchors <pe_dump.bin> [--query s1,s2,...] [--out anchors.json] [--format human|json]".into(),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let pe_path = PathBuf::from(target);
    let is_mapped = !args.iter().any(|a| a == "--disk");
    let max_hits: usize = flag_value(args, "--max-hits")
        .and_then(|s| s.parse().ok())
        .unwrap_or(16);
    let max_xrefs: usize = flag_value(args, "--max-xrefs")
        .and_then(|s| s.parse().ok())
        .unwrap_or(16);
    let out_path = flag_value(args, "--out").map(PathBuf::from);
    let custom_queries: Vec<String> = flag_value(args, "--query")
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let bytes = match fs::read(&pe_path) {
        Ok(b) => b,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0971".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to read PE image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };
    let pe = match backlot_scan::PeImageView::parse(&bytes, is_mapped) {
        Ok(v) => v,
        Err(e) => {
            report.push(Diagnostic {
                code: "E0972".into(),
                severity: Severity::Error,
                path: Some(pe_path.display().to_string()),
                field: None,
                message: format!("failed to parse PE32+ image: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let query_refs: Vec<&str> = if custom_queries.is_empty() {
        backlot_scan::DEFAULT_RAGE_STRING_ANCHORS.to_vec()
    } else {
        custom_queries.iter().map(String::as_str).collect()
    };
    let mod_name = pe_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("pe_image.bin");
    let anchor_dump =
        backlot_scan::build_anchor_dump(&pe, mod_name, &query_refs, max_hits, max_xrefs);

    if let Some(out) = &out_path {
        let json = match serde_json::to_vec_pretty(&anchor_dump) {
            Ok(j) => j,
            Err(e) => {
                report.push(Diagnostic {
                    code: "E0973".into(),
                    severity: Severity::Error,
                    path: Some(out.display().to_string()),
                    field: None,
                    message: format!("failed to serialize anchor report: {e}"),
                    hint: None,
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        };
        if let Err(e) = backlot_bridge::write_file_atomic(out, &json) {
            report.push(Diagnostic {
                code: "E0974".into(),
                severity: Severity::Error,
                path: Some(out.display().to_string()),
                field: None,
                message: format!("failed to write anchor report: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    for entry in &anchor_dump.anchors {
        let xrefs_summary: Vec<String> = entry
            .xrefs
            .iter()
            .map(|x| match x.prologue_hint_rva {
                Some(p) => format!("0x{:x}(fn~0x{:x},calls={})", x.instr_rva, p, x.nearby_call_targets.len()),
                None => format!("0x{:x}(calls={})", x.instr_rva, x.nearby_call_targets.len()),
            })
            .collect();
        report.push(Diagnostic {
            code: "I0970".into(),
            severity: Severity::Info,
            path: out_path.as_ref().map(|p| p.display().to_string()),
            field: Some(entry.needle.clone()),
            message: format!(
                "hits={} string_rvas=[{}] xrefs=[{}]",
                entry.hit_count,
                entry
                    .string_rvas
                    .iter()
                    .map(|r| format!("0x{r:x}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                xrefs_summary.join(", ")
            ),
            hint: None,
        });
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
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
    use std::io::{BufRead, BufReader, Write};
    let mut report = DiagnosticReport::new("profile");
    let port: u16 = flag_value(args, "--port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(backlot_bridge::DEFAULT_STUDIO_IPC_PORT);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1)) else {
        report.push(Diagnostic {
            code: "E0801".into(),
            severity: Severity::Error,
            path: None,
            field: None,
            message: format!("failed to connect to Studio IPC on 127.0.0.1:{port}"),
            hint: Some("Start a live Backlot session before querying profiler stats.".into()),
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };
    let Ok(bytes) = backlot_bridge::encode_ipc_line(&backlot_bridge::StudioIpcRequest::GetProfilerStats) else {
        return ExitCode::FAILURE;
    };
    if stream.write_all(&bytes).is_err() {
        return ExitCode::FAILURE;
    }
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    if reader.read_line(&mut line).is_err() {
        return ExitCode::FAILURE;
    }
    match backlot_bridge::decode_ipc_line::<backlot_bridge::StudioIpcResponse>(&line) {
        Ok(backlot_bridge::StudioIpcResponse::ProfilerStats { entries }) => {
            for e in entries {
                report.push(Diagnostic {
                    code: "I0800".into(),
                    severity: Severity::Info,
                    path: None,
                    field: Some(e.plugin_id.clone()),
                    message: format!(
                        "{}: calls={} ema={:.2}us avg={:.2}us max={}us errors={}",
                        e.plugin_id, e.call_count, e.ema_us, e.avg_us, e.max_us, e.error_count
                    ),
                    hint: None,
                });
            }
            println!("{}", report.render(format));
            ExitCode::SUCCESS
        }
        _ => ExitCode::FAILURE,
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

#[derive(Debug, serde::Deserialize)]
struct DiskBootSelfTestCheck {
    name: String,
    passed: bool,
    elapsed_us: u64,
    detail: String,
}

#[derive(Debug, serde::Deserialize)]
struct DiskBootSelfTestReport {
    passed: bool,
    checks: Vec<DiskBootSelfTestCheck>,
}

fn parse_boot_selftest_summary(
    raw: &str,
) -> Result<backlot_bridge::ipc::LiveBootSelfTestSummary, serde_json::Error> {
    if let Ok(summary) = serde_json::from_str::<backlot_bridge::ipc::LiveBootSelfTestSummary>(raw) {
        return Ok(summary);
    }
    let report: DiskBootSelfTestReport = serde_json::from_str(raw)?;
    let failed_checks = report.checks.iter().filter(|c| !c.passed).count();
    let details = report
        .checks
        .iter()
        .map(|c| {
            format!(
                "{}: {} ({} us) - {}",
                c.name,
                if c.passed { "PASS" } else { "FAIL" },
                c.elapsed_us,
                c.detail
            )
        })
        .collect();
    Ok(backlot_bridge::ipc::LiveBootSelfTestSummary {
        passed: report.passed,
        total_checks: report.checks.len(),
        failed_checks,
        details,
    })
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
            Ok(raw) => match parse_boot_selftest_summary(&raw) {
                Ok(summary) => boot_selftest = Some(summary),
                Err(e) => boot_selftest_error = Some(e.to_string()),
            },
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

fn cmd_doctor(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("doctor");
    let game_root = PathBuf::from(flag_value(args, "--game-root").unwrap_or("."));
    let data_root_override = flag_value(args, "--data-root").map(PathBuf::from);
    let port: u16 = flag_value(args, "--port")
        .and_then(|s| s.parse().ok())
        .unwrap_or(backlot_bridge::DEFAULT_STUDIO_IPC_PORT);
    let tail_lines: usize = flag_value(args, "--lines")
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);

    let snap = collect_doctor_snapshot(&game_root, data_root_override, tail_lines);
    let live_ipc = studio::handle_live_status_api(port);

    report.push(Diagnostic {
        code: "I0950".into(),
        severity: Severity::Info,
        path: Some(snap.game_root.clone()),
        field: Some("install".into()),
        message: format!(
            "present=[{}] packs={} plugins={} data_root={}",
            snap.present_files.join(", "),
            snap.pack_count,
            snap.plugin_count,
            snap.data_root
        ),
        hint: if !snap.present_files.iter().any(|f| f == "Backlot/Backlot.asi") {
            Some("Pass `--game-root <GAME_DIR>` pointing to your GTA6.exe / RDR2.exe folder.".into())
        } else {
            None
        },
    });

    report.push(Diagnostic {
        code: "I0951".into(),
        severity: Severity::Info,
        path: None,
        field: Some("ipc".into()),
        message: if let Some(st) = &live_ipc.status {
            format!(
                "connected=true port={} target={} tick={} active_scenes={} packs={} plugins={}",
                live_ipc.port, st.game_build, st.tick, st.active_scenes, st.loaded_packs, st.loaded_plugins
            )
        } else {
            format!("connected=false port={} (game offline)", live_ipc.port)
        },
        hint: None,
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
            severity: Severity::Warning,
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
            code: if st.passed { "I0955" } else { "W0955" }.into(),
            severity: if st.passed {
                Severity::Info
            } else {
                Severity::Warning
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
            code: "W0955".into(),
            severity: Severity::Warning,
            path: snap.boot_selftest_path.clone(),
            field: Some("boot_selftest".into()),
            message: format!("failed to parse boot_selftest.json: {err}"),
            hint: Some("Check that logs/boot_selftest.json is valid UTF-8 JSON.".into()),
        });
    }

    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod doctor_tests {
    use super::*;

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

    #[test]
    fn doctor_parses_runtime_boot_selftest_report_format() {
        let raw = r#"{
          "timestamp_unix_ms": 1795981176976,
          "passed": true,
          "total_elapsed_us": 86,
          "checks": [
            { "name": "inertializer", "passed": true, "elapsed_us": 1, "detail": "ok" },
            { "name": "corridor_solver", "passed": false, "elapsed_us": 2, "detail": "bad" }
          ]
        }"#;
        let summary = parse_boot_selftest_summary(raw).expect("parse runtime report");
        assert!(summary.passed);
        assert_eq!(summary.total_checks, 2);
        assert_eq!(summary.failed_checks, 1);
        assert_eq!(summary.details.len(), 2);
        assert!(summary.details[0].contains("inertializer: PASS"));
        assert!(summary.details[1].contains("corridor_solver: FAIL"));
    }
}
