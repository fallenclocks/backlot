use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_bridge::{
    bone_id_to_name, decode_ipc_line, encode_ipc_line, hash_canonical_str, ActorStateFlags,
    GameBridge, LiveSessionStatus, MockBridge, SceneCommand, SkeletonMetrics, StampedCommand,
    StudioIpcRequest, StudioIpcResponse, TransformPod, WitnessEvent, WorldSnapshot,
    DEFAULT_STUDIO_IPC_PORT,
};
use backlot_cast::{ActorSim, CustomMeterState, SimProposal};
use backlot_stage::{
    compute_capture_radius_m, discover_manifest_paths, lint_manifest, lint_pack_set,
    load_packs_from_dir, manifest::ActionWindowKind, parse_manifest_toml, sample_weight_curve,
    solve_pair_alignment_probe, AlignmentNudge, AlignmentNudgeStore, AlignmentProbeReport, Bclip,
    LintIssue, LintSeverity, ManifestManager, NudgeKey, PackManifest, SampledClipPose, ScenePhase,
    SceneRunner,
};
use serde::{Deserialize, Serialize};

const STUDIO_HTML: &str = include_str!("studio_ui.html");

#[derive(Debug, Deserialize)]
pub struct IkRequest {
    pub actor_a_cm: f32,
    pub actor_b_cm: f32,
    pub separation_m: f32,
    pub max_knee_flex_deg: f32,
    pub allow_pelvis_compensation: bool,
}

#[derive(Debug, Serialize)]
pub struct IkResponse {
    pub report: AlignmentProbeReport,
    pub hash_a: String,
    pub hash_b: String,
}

#[derive(Debug, Deserialize)]
pub struct SimRequest {
    #[serde(default = "default_scene_id")]
    pub scene_id: String,
    pub hot_reload: bool,
    pub witness_alert: bool,
    pub combat_interrupt: bool,
    #[serde(default = "default_a_cm")]
    pub actor_a_cm: f32,
    #[serde(default = "default_b_cm")]
    pub actor_b_cm: f32,
    #[serde(default = "default_sep")]
    pub separation_m: f32,
    #[serde(default = "default_knee")]
    pub max_knee_flex_deg: f32,
    #[serde(default = "default_true")]
    pub allow_pelvis_compensation: bool,
    #[serde(default = "default_intensity")]
    pub intensity: f32,
    #[serde(default)]
    pub nudge_dy_mm: f32,
    #[serde(default)]
    pub nudge_dz_mm: f32,
}

fn default_scene_id() -> String {
    "cqc_wall_pin".into()
}
fn default_a_cm() -> f32 {
    196.0
}
fn default_b_cm() -> f32 {
    152.0
}
fn default_sep() -> f32 {
    0.55
}
fn default_knee() -> f32 {
    48.0
}
fn default_true() -> bool {
    true
}
fn default_intensity() -> f32 {
    0.5
}

#[derive(Debug, Serialize)]
pub struct SimFrameView {
    pub tick: u64,
    pub sim_time_sec: f64,
    pub active_node: String,
    pub posture: String,
    pub generation: u64,
    pub loaded_dicts: usize,
    pub witness_active: bool,
    pub combat_aborted: bool,
    pub hit_flash: bool,
    pub outfit_swapped: bool,
    pub ik_weight: f32,
    pub ik_report: AlignmentProbeReport,
    pub commands: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct SimResponse {
    pub scene_id: String,
    pub capture_radius_m: f32,
    pub capture_radius_auto: bool,
    pub frames: Vec<SimFrameView>,
    pub hash_a: String,
    pub hash_b: String,
    pub final_leaked_dicts: usize,
    pub final_unclosed_outfits: usize,
    pub final_active_cameras: usize,
    pub final_leaked_props: usize,
}

#[derive(Debug, Serialize)]
pub struct ClipListItem {
    pub rel_path: String,
    pub fps: u16,
    pub frame_count: u32,
    pub duration_ms: u32,
    pub bone_count: u16,
    pub marker_count: u16,
}

#[derive(Debug, Serialize)]
pub struct ClipListResponse {
    pub clips: Vec<ClipListItem>,
}

#[derive(Debug, Serialize)]
pub struct ClipSampleResponse {
    pub rel_path: String,
    pub fps: u16,
    pub frame_count: u32,
    pub duration_ms: u32,
    pub track_names: Vec<String>,
    pub pose: SampledClipPose,
}

#[derive(Debug, Serialize)]
pub struct PackSceneEntry {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Serialize)]
pub struct PackStatusResponse {
    pub mtime_ms: u64,
    pub ok: bool,
    pub pack_id: String,
    pub pack_version: String,
    pub scenes: Vec<PackSceneEntry>,
    pub parse_error: Option<String>,
    pub issues: Vec<LintIssue>,
}

fn file_mtime_ms(path: &std::path::Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn load_studio_packs(pack_path: &std::path::Path) -> Result<Vec<PackManifest>, String> {
    if pack_path.is_file() || pack_path.join("manifest.toml").is_file() {
        let manifest_path = if pack_path.is_dir() {
            pack_path.join("manifest.toml")
        } else {
            pack_path.to_path_buf()
        };
        let text = fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?;
        let manifest = parse_manifest_toml(&text).map_err(|e| e.to_string())?;
        Ok(vec![manifest])
    } else {
        load_packs_from_dir(pack_path)
            .map(|loaded| loaded.packs)
            .map_err(|issues| {
                issues
                    .into_iter()
                    .map(|i| format!("[{}] {}", i.code, i.message))
                    .collect::<Vec<_>>()
                    .join("; ")
            })
    }
}

pub fn handle_pack_api(pack_path: &Path) -> PackStatusResponse {
    if pack_path.is_file() || pack_path.join("manifest.toml").is_file() {
        let single_path = if pack_path.is_dir() {
            pack_path.join("manifest.toml")
        } else {
            pack_path.to_path_buf()
        };
        let mtime_ms = file_mtime_ms(&single_path);

        let text = match fs::read_to_string(&single_path) {
            Ok(t) => t,
            Err(e) => {
                return PackStatusResponse {
                    mtime_ms,
                    ok: false,
                    pack_id: "<unreadable>".into(),
                    pack_version: "0.0.0".into(),
                    scenes: Vec::new(),
                    parse_error: Some(e.to_string()),
                    issues: Vec::new(),
                };
            }
        };

        return match parse_manifest_toml(&text) {
            Ok(m) => {
                let issues = lint_manifest(&m);
                let ok = issues
                    .iter()
                    .all(|i| i.severity != LintSeverity::Error);
                let scenes = m
                    .scenes
                    .iter()
                    .map(|s| PackSceneEntry {
                        id: s.id.clone(),
                        display_name: s.display_name.clone(),
                    })
                    .collect();
                PackStatusResponse {
                    mtime_ms,
                    ok,
                    pack_id: m.pack.id,
                    pack_version: m.pack.version,
                    scenes,
                    parse_error: None,
                    issues,
                }
            }
            Err(e) => PackStatusResponse {
                mtime_ms,
                ok: false,
                pack_id: "<parse-error>".into(),
                pack_version: "0.0.0".into(),
                scenes: Vec::new(),
                parse_error: Some(e.to_string()),
                issues: Vec::new(),
            },
        };
    }

    match load_packs_from_dir(pack_path) {
        Ok(loaded) => {
            let issues = lint_pack_set(&loaded.packs);
            let ok = issues
                .iter()
                .all(|i| i.severity != LintSeverity::Error);
            let scenes = loaded
                .packs
                .iter()
                .flat_map(|m| {
                    m.scenes.iter().map(|s| PackSceneEntry {
                        id: s.id.clone(),
                        display_name: s.display_name.clone(),
                    })
                })
                .collect();
            let pack_id = if loaded.packs.len() == 1 {
                loaded.packs[0].pack.id.clone()
            } else {
                loaded
                    .packs
                    .iter()
                    .map(|p| p.pack.id.as_str())
                    .collect::<Vec<_>>()
                    .join(" + ")
            };
            let pack_version = if loaded.packs.len() == 1 {
                loaded.packs[0].pack.version.clone()
            } else {
                format!("{} ({} packs)", loaded.packs[0].pack.version, loaded.packs.len())
            };
            PackStatusResponse {
                mtime_ms: loaded.latest_mtime_ms,
                ok,
                pack_id,
                pack_version,
                scenes,
                parse_error: None,
                issues,
            }
        }
        Err(load_issues) => {
            let mtime_ms = discover_manifest_paths(pack_path)
                .map(|paths| paths.iter().map(|p| file_mtime_ms(p)).max().unwrap_or(0))
                .unwrap_or(0);
            let parse_error = Some(
                load_issues
                    .iter()
                    .map(|i| format!("[{}] {}", i.code, i.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            );
            let issues = load_issues
                .into_iter()
                .map(|i| LintIssue {
                    code: i.code,
                    severity: LintSeverity::Error,
                    field: i.pack_id.or(i.path).unwrap_or_default(),
                    message: i.message,
                    hint: i.hint,
                })
                .collect();
            PackStatusResponse {
                mtime_ms,
                ok: false,
                pack_id: "<load-error>".into(),
                pack_version: "0.0.0".into(),
                scenes: Vec::new(),
                parse_error,
                issues,
            }
        }
    }
}

fn metrics_from_height_cm(cm: f32) -> SkeletonMetrics {
    let h_mm = (cm.clamp(80.0, 240.0) * 10.0) as u16;
    let upper_leg = (h_mm as f32 * 0.268) as u16;
    let lower_leg = (h_mm as f32 * 0.262) as u16;
    // Slight 1% natural standing micro-flex keeps feet planted on ground without triggering 0.995 clamp.
    let pelvis = ((upper_leg + lower_leg) as f32 * 0.99) as u16;
    let shoulder = (h_mm as f32 * 0.822) as u16;
    let arm_span = (h_mm as f32 * 1.005) as u16;
    SkeletonMetrics::from_measurements_mm(pelvis, shoulder, arm_span, upper_leg, lower_leg, 25)
}

fn smoothstep(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

pub fn handle_ik_api(req: IkRequest) -> IkResponse {
    let a = metrics_from_height_cm(req.actor_a_cm);
    let b = metrics_from_height_cm(req.actor_b_cm);
    let report = solve_pair_alignment_probe(
        a,
        b,
        req.separation_m,
        0.0,
        req.allow_pelvis_compensation,
        req.max_knee_flex_deg,
        [0.0, 0.0, 0.0],
    );
    IkResponse {
        report,
        hash_a: format!("{:08x}", a.hash & 0xFFFF_FFFF),
        hash_b: format!("{:08x}", b.hash & 0xFFFF_FFFF),
    }
}

pub fn handle_sim_api(pack_path: &Path, req: SimRequest) -> Result<SimResponse, String> {
    let packs = load_studio_packs(pack_path)?;

    let Some((first_pack_id, first_scene)) = packs
        .iter()
        .find_map(|p| p.scenes.first().map(|s| (p.pack.id.as_str(), s)))
    else {
        return Err("pack defines no scenes".into());
    };
    let (chosen_pack_id, chosen_scene) = packs
        .iter()
        .find_map(|p| {
            p.scenes
                .iter()
                .find(|s| s.id == req.scene_id)
                .map(|s| (p.pack.id.as_str(), s))
        })
        .unwrap_or((first_pack_id, first_scene));
    let scene_id = chosen_scene.id.clone();
    let pack_root = if pack_path.is_file() {
        pack_path.parent().unwrap_or(pack_path)
    } else {
        pack_path
    };
    let mut node_bclips: BTreeMap<String, Bclip> = BTreeMap::new();
    for node in &chosen_scene.nodes {
        if let Some(rel) = node
            .clips
            .iter()
            .find(|c| c.role == "initiator")
            .or_else(|| node.clips.first())
            .and_then(|c| c.bclip_path.as_deref())
        {
            let direct = pack_root.join(rel);
            let loaded = Bclip::load_from_file(&direct).ok().or_else(|| {
                fs::read_dir(pack_root).ok()?.find_map(|entry| {
                    let sub = entry.ok()?.path().join(rel);
                    Bclip::load_from_file(&sub).ok()
                })
            });
            if let Some(bclip) = loaded {
                node_bclips.insert(node.id.clone(), bclip);
            }
        }
    }
    let witness_tag = chosen_scene
        .visibility_tags
        .first()
        .map(String::as_str)
        .unwrap_or("public_disturbance");

    let skel_a = metrics_from_height_cm(req.actor_a_cm);
    let skel_b = metrics_from_height_cm(req.actor_b_cm);
    let capture_radius_m = compute_capture_radius_m(chosen_scene, skel_a);
    let capture_radius_auto = chosen_scene.approach.capture_radius_m.is_none();

    let mut bridge = MockBridge::default();
    let initiator = bridge.spawn_actor(421, TransformPod::IDENTITY, skel_a, true);
    let target = bridge.spawn_actor(
        422,
        TransformPod {
            position: [0.0, req.separation_m, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        skel_b,
        false,
    );
    let witness = bridge.spawn_actor(
        423,
        TransformPod {
            position: [5.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        SkeletonMetrics::preset_average(),
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&packs, &mut init_cmds);
    let mut runner = SceneRunner::default();
    let mut sim = ActorSim::new(64);
    sim.set_custom_meter(
        422,
        "needs:composure",
        CustomMeterState {
            value: 0.9,
            decay_per_sec: 0.05,
            min: 0.0,
            max: 1.0,
        },
    );

    let scene_full_id = format!("{chosen_pack_id}:{scene_id}");
    let scene_hash = hash_canonical_str(&scene_full_id);
    let mut active_scene_id = None;
    let mut snap = WorldSnapshot::with_capacity(8, 32, 4, 4);
    let mut frames = Vec::with_capacity(180);
    let mut current_gen = 1u64;
    let mut witness_seen = false;
    let mut combat_aborted = false;
    let mut outfit_swapped = false;
    let mut play_start_tick: Option<u64> = None;
    let mut arrived_sep: Option<f32> = None;

    let mut nudges = AlignmentNudgeStore::default();
    nudges.set(
        NudgeKey {
            scene_hash,
            skel_a: skel_a.hash,
            skel_b: skel_b.hash,
        },
        AlignmentNudge {
            dx_m: 0.0,
            dy_m: req.nudge_dy_mm / 1000.0,
            dz_m: req.nudge_dz_mm / 1000.0,
            yaw_rad: 0.0,
        },
    );
    let mut intensity_applied = false;

    for tick in 1..=180u64 {
        bridge.capture_snapshot(tick, &mut snap);
        if req.witness_alert && tick == 60 {
            snap.witnesses.push(WitnessEvent {
                witness,
                subject: initiator,
                distance_m: 11.0,
                line_of_sight: true,
            });
            witness_seen = true;
        }
        if req.combat_interrupt && tick == 120 {
            if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == target) {
                a.flags.insert(ActorStateFlags::IN_COMBAT);
            }
        }

        let mut tick_cmds = Vec::new();
        if tick == 1 {
            tick_cmds.append(&mut init_cmds);
        }

        if tick == 1 || tick.is_multiple_of(60) {
            let active_actors = if active_scene_id.is_some() {
                vec![initiator, target]
            } else {
                vec![]
            };
            let proposals = sim.tick_1hz(
                &snap,
                &active_actors,
                Some(hash_canonical_str(witness_tag)),
                &mut tick_cmds,
            );
            for p in proposals {
                if let SimProposal::EmergencyAbortActor { .. } = p {
                    if let Some(sid) = active_scene_id.take() {
                        runner.abort_scene(&mut manager, sid, &mut tick_cmds);
                        combat_aborted = true;
                        outfit_swapped = false;
                    }
                }
            }
        }

        if tick == 5 {
            let mut roles = BTreeMap::new();
            roles.insert("initiator".into(), initiator);
            roles.insert("target".into(), target);
            active_scene_id = runner.start_scene(&mut manager, scene_hash, roles, None, &mut tick_cmds);
        }

        if req.hot_reload && tick == 45 {
            current_gen = manager.swap_packs(&packs, &mut tick_cmds);
        }

        runner.tick_with_nudges(&mut manager, &snap, &sim, Some(&nudges), &mut tick_cmds);
        if let Some(sid) = active_scene_id {
            if runner.scene_phase(sid).is_none() {
                active_scene_id = None;
                outfit_swapped = false;
            } else if !intensity_applied
                && matches!(runner.scene_phase(sid), Some(ScenePhase::Playing))
            {
                runner.set_scene_intensity(sid, req.intensity, &mut tick_cmds);
                intensity_applied = true;
            }
        }

        if tick == 178 {
            if let Some(sid) = active_scene_id.take() {
                runner.abort_scene(&mut manager, sid, &mut tick_cmds);
                outfit_swapped = false;
            }
            current_gen = manager.swap_packs(&[], &mut tick_cmds);
        }

        for cmd in &tick_cmds {
            match cmd {
                SceneCommand::SwapVariation { .. } => outfit_swapped = true,
                SceneCommand::RestoreActorAppearance { .. } => outfit_swapped = false,
                _ => {}
            }
        }

        let cmd_strings: Vec<String> = tick_cmds.iter().map(|c| format!("{c:?}")).collect();
        let stamped: Vec<StampedCommand> = tick_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: tick,
                command,
            })
            .collect();
        bridge.execute_commands(tick, &stamped);

        let init_y = snap
            .actors
            .iter()
            .find(|a| a.handle == initiator)
            .map(|a| a.root.position[1])
            .unwrap_or(0.0);
        let targ_y = snap
            .actors
            .iter()
            .find(|a| a.handle == target)
            .map(|a| a.root.position[1])
            .unwrap_or(req.separation_m);
        let live_sep = (targ_y - init_y).max(0.24);

        let is_approaching = active_scene_id
            .and_then(|sid| runner.scene_phase(sid))
            .is_some_and(|p| matches!(p, ScenePhase::Approaching { .. }));

        if active_scene_id.is_some() && !is_approaching {
            play_start_tick.get_or_insert(tick);
            arrived_sep.get_or_insert(live_sep);
        }
        let play_tick = play_start_tick.map_or(0, |s| tick.saturating_sub(s));
        let base_sep = arrived_sep.unwrap_or(live_sep);

        let active_node = match active_scene_id {
            None => {
                if combat_aborted {
                    "aborted (combat)".to_string()
                } else {
                    "idle / restored".to_string()
                }
            }
            Some(_) if is_approaching => "stage1: walk_approach".to_string(),
            Some(sid) => runner
                .current_node_id(sid)
                .unwrap_or("idle / restored")
                .to_string(),
        };
        let node_t = active_scene_id
            .and_then(|sid| runner.node_elapsed_sec(sid))
            .unwrap_or(0.0);
        let current_spec_node = chosen_scene.nodes.iter().find(|n| n.id == active_node);

        let posture = current_spec_node
            .map(|n| match (n.posture_in, n.posture_out) {
                (Some(a), Some(b)) if a != b => format!("{a:?} -> {b:?}").to_lowercase(),
                (Some(a), _) => format!("{a:?}").to_lowercase(),
                _ => "standing".to_string(),
            })
            .unwrap_or_else(|| {
                if active_node.starts_with("stage1") {
                    "locomotion".to_string()
                } else {
                    "standing".to_string()
                }
            });

        // Drive live procedural motion & IK weight curve scaled by scene intensity (0.7x..=1.5x).
        let rate_scale = 0.70 + 0.80 * req.intensity.clamp(0.0, 1.0);
        let t_sec = (snap.sim_time_sec as f32) * rate_scale;
        let idle_bob = 0.01 * (t_sec * 2.0).sin();
        let idle_offset = [0.0, -0.32, -0.40 + idle_bob];
        let mut hit_flash = active_scene_id.is_some_and(|sid| {
            runner
                .active_windows(sid)
                .iter()
                .any(|w| w.kind == ActionWindowKind::Hit)
        });
        let (frame_sep, ik_weight, target_offset, comp_enabled, generic_env) = match active_node.as_str() {
            "stage1: walk_approach" => (live_sep, 0.0, [0.0, -0.32, -0.40], false, 0.0),
            // --- Wall Pin ---
            "approach_grab" => {
                let p = (play_tick as f32 / 35.0).clamp(0.0, 1.0);
                let ease = p * p * (3.0 - 2.0 * p);
                let hand_z_off = -0.35 * (1.0 - ease);
                let hand_y_off = -0.22 * (1.0 - ease);
                (base_sep, ease, [0.0, hand_y_off, hand_z_off], req.allow_pelvis_compensation && ease > 0.15, 0.0)
            }
            "pin_hold" => {
                let osc_y = 0.025 * (t_sec * 4.2).sin();
                let osc_z = 0.020 * (t_sec * 3.1).cos();
                (base_sep + osc_y, 1.0, [0.0, 0.0, osc_z], req.allow_pelvis_compensation, 0.0)
            }
            // --- 3-Hit Punch Combo ---
            "jab_lead" => {
                let phase = (play_tick as f32 / 48.0).clamp(0.0, 1.0);
                let strike = (phase * std::f32::consts::PI).sin().powf(2.0);
                hit_flash = hit_flash || (20..=28).contains(&play_tick);
                let recoil = if (23..=37).contains(&play_tick) { 0.08 * ((37 - play_tick) as f32 / 14.0) } else { 0.0 };
                let hand_y = -0.35 * (1.0 - strike);
                let hand_z = -0.10 * (1.0 - strike) + 0.18 * strike;
                (base_sep + 0.06 + recoil, strike, [0.0, hand_y, hand_z], req.allow_pelvis_compensation, 0.0)
            }
            "cross_body" => {
                let phase = ((play_tick.saturating_sub(48)) as f32 / 54.0).clamp(0.0, 1.0);
                let strike = (phase * std::f32::consts::PI).sin().powf(2.0);
                hit_flash = hit_flash || (70..=79).contains(&play_tick);
                let recoil = if (73..=91).contains(&play_tick) { 0.14 * ((91 - play_tick) as f32 / 18.0) } else { 0.0 };
                let hand_y = -0.40 * (1.0 - strike);
                let hand_z = -0.18 * (1.0 - strike) - 0.06 * strike;
                (base_sep + recoil, strike, [0.0, hand_y, hand_z], req.allow_pelvis_compensation, 0.0)
            }
            "uppercut_finish" => {
                let phase = ((play_tick.saturating_sub(102)) as f32 / 66.0).clamp(0.0, 1.0);
                let strike = (phase * std::f32::consts::PI).sin().powf(1.6);
                hit_flash = hit_flash || (125..=137).contains(&play_tick);
                let recoil = if (129..=160).contains(&play_tick) { 0.22 * ((160 - play_tick) as f32 / 31.0) } else { 0.0 };
                let hand_y = -0.30 * (1.0 - strike);
                let hand_z = -0.42 * (1.0 - strike) + 0.22 * strike;
                (base_sep - 0.04 + recoil, strike, [0.0, hand_y, hand_z], req.allow_pelvis_compensation, 0.0)
            }
            _ => {
                if let Some(node) = current_spec_node {
                    let dur = node.duration_sec.max(0.1);
                    let clip_in = node.clips.first().map_or(0.25, |c| c.blend_in_sec);
                    let clip_out = node.clips.first().map_or(0.25, |c| c.blend_out_sec);
                    let blend_in = clip_in.max(0.45).min(dur * 0.42);
                    let blend_out = clip_out.max(0.45).min(dur * 0.42);
                    let ease_in = smoothstep(node_t / blend_in);
                    let ease_out = if node.looping {
                        1.0
                    } else {
                        smoothstep((dur - node_t).max(0.0) / blend_out)
                    };
                    let env = ease_in * ease_out;

                    let a_shoulder_z =
                        (skel_a.shoulder_height_mm as u32 + skel_a.heel_offset_mm as u32) as f32
                            / 1000.0;
                    let b_shoulder_z =
                        (skel_b.shoulder_height_mm as u32 + skel_b.heel_offset_mm as u32) as f32
                            / 1000.0;
                    let arm_len = (skel_a.arm_span_mm as f32 / 1000.0) * 0.42;
                    let mut sep = base_sep.max(0.30);
                    if let Some(bclip) = node_bclips.get(&node.id) {
                        if let Some(rm) = &bclip.root_motion {
                            let fps = bclip.header.fps.max(1) as f32;
                            let frame_idx =
                                ((node_t * fps).floor() as usize).min(rm.len().saturating_sub(1));
                            let root_y_disp: f32 =
                                rm.iter().take(frame_idx + 1).map(|s| s.delta_m[1]).sum();
                            sep = (sep - root_y_disp).max(0.32);
                        }
                    }
                    let max_clear_y = (sep - 0.16).max(0.14);

                    let node_lower = node.id.to_ascii_lowercase();
                    let clip_lower = node
                        .clips
                        .first()
                        .map(|c| c.anim_clip.to_ascii_lowercase())
                        .unwrap_or_default();
                    let has_tag = |tags: &[&str]| {
                        tags.iter()
                            .any(|tag| node_lower.contains(tag) || clip_lower.contains(tag))
                    };

                    let (hand_y, hand_z, sep_out) =
                        if has_tag(&["greet", "wave", "nod", "hello", "checkin"]) {
                            let wave = (node_t * 6.5).sin();
                            (
                                (arm_len * 0.34).min(max_clear_y) + 0.055 * wave,
                                a_shoulder_z + 0.06 + 0.045 * (node_t * 6.5 + 0.8).sin(),
                                sep,
                            )
                        } else if has_tag(&["deescalate", "calm", "hands_up", "surrender"]) {
                            (
                                (arm_len * 0.30).min(max_clear_y) + 0.02 * (node_t * 3.0).sin(),
                                a_shoulder_z + 0.04 + 0.025 * (node_t * 2.4).cos(),
                                sep + 0.08 * env,
                            )
                        } else if has_tag(&["standoff", "confront", "guard", "threat"]) {
                            (
                                (arm_len * 0.38).min(max_clear_y) + 0.025 * (node_t * 3.4).sin(),
                                a_shoulder_z - 0.14 + 0.025 * (node_t * 2.6).cos(),
                                sep,
                            )
                        } else {
                            (
                                (arm_len * 0.34).min(max_clear_y) + 0.035 * (node_t * 4.0).sin(),
                                a_shoulder_z - 0.22 + 0.04 * (node_t * 3.2).cos(),
                                sep,
                            )
                        };

                    let goal_off = [0.0, hand_y - sep_out, hand_z - b_shoulder_z];
                    let base_off = lerp3(idle_offset, goal_off, env);

                    if let Some(pin) = node.ik_pins.first() {
                        let raw_w = sample_weight_curve(&pin.weight_curve, node_t).clamp(0.0, 1.0);
                        let start_w = sample_weight_curve(&pin.weight_curve, 0.0).clamp(0.0, 1.0);
                        let end_w = sample_weight_curve(&pin.weight_curve, dur).clamp(0.0, 1.0);
                        let pin_ease_in = if start_w > 0.5 { ease_in } else { 1.0 };
                        let pin_ease_out = if !node.looping && end_w > 0.5 { ease_out } else { 1.0 };
                        let w = raw_w * pin_ease_in * pin_ease_out;
                        let off = lerp3(base_off, pin.offset_local, w);
                        (
                            sep_out,
                            w,
                            off,
                            req.allow_pelvis_compensation && w > 0.1,
                            env * (1.0 - w),
                        )
                    } else {
                        (sep_out, 0.0, base_off, false, env)
                    }
                } else {
                    (live_sep, 0.0, idle_offset, false, 0.0)
                }
            }
        };

        let mut ik_report = solve_pair_alignment_probe(
            skel_a,
            skel_b,
            frame_sep,
            0.0,
            comp_enabled,
            req.max_knee_flex_deg,
            target_offset,
        );

        if generic_env > 0.0 {
            if let Some(node) = current_spec_node {
                let node_lower = node.id.to_ascii_lowercase();
                let is_greeting = node_lower.contains("greet")
                    || node_lower.contains("nod")
                    || node.clips.iter().any(|c| {
                        let cl = c.anim_clip.to_ascii_lowercase();
                        cl.contains("greet") || cl.contains("nod")
                    });
                if is_greeting {
                    let nod = (node_t * 4.5).sin().max(0.0) * generic_env;
                    if let Some((_, head)) = ik_report
                        .actor_b_joints_2d
                        .iter_mut()
                        .find(|(name, _)| name == "head")
                    {
                        head[0] -= 0.03 * nod;
                        head[1] -= 0.025 * nod;
                    }
                }
            }
        }

        // Stage 1: animate a natural walking stride for Actor A while MockBridge advances init_y.
        if active_node == "stage1: walk_approach" {
            let stride = init_y * 6.0;
            let a_leg_l = skel_a.lower_leg_mm as f32 / 1000.0;
            let a_stand_p = skel_a.pelvis_height_mm as f32 / 1000.0;
            let a_stand_s = skel_a.shoulder_height_mm as f32 / 1000.0;
            let a_arm_u = (skel_a.arm_span_mm as f32 / 1000.0) * 0.185;
            let a_arm_l = (skel_a.arm_span_mm as f32 / 1000.0) * 0.175;

            let foot_swing = stride.cos() * 0.22;
            let foot_lift = stride.sin().max(0.0) * 0.13;
            let knee_y = foot_swing * 0.55 + 0.07;
            let knee_z = (a_leg_l + foot_lift * 0.65).min(a_stand_p - 0.15);
            let pelvis_bob = (stride * 2.0).sin().abs() * 0.025;
            let pelvis_z = a_stand_p + pelvis_bob;
            let shoulder_z = a_stand_s + pelvis_bob;
            let arm_swing = -stride.cos() * 0.22;
            let elbow_y = arm_swing * 0.55;
            let elbow_z = shoulder_z - a_arm_u * 0.92;
            let hand_y = arm_swing + 0.06;
            let hand_z = elbow_z - a_arm_l * 0.88;

            ik_report.pelvis_drop_mm = 0.0;
            ik_report.knee_flex_deg = 18.0 + stride.sin().max(0.0) * 28.0;
            ik_report.foot_penetration_mm = 0.0;
            ik_report.hand_error_mm = 0.0;
            ik_report.hyperextension_clamped = false;
            ik_report.pole_flip_detected = false;
            ik_report.actor_a_joints_2d = vec![
                ("foot".into(), [foot_swing, 0.025 + foot_lift]),
                ("knee".into(), [knee_y, knee_z]),
                ("pelvis".into(), [0.0, pelvis_z]),
                ("shoulder".into(), [0.03, shoulder_z]),
                ("head".into(), [0.05, shoulder_z + 0.24]),
                ("elbow".into(), [elbow_y, elbow_z]),
                ("hand".into(), [hand_y, hand_z]),
            ];
        }

        // Apply live per-pair alignment nudge (dY, dZ) to Actor A during Stage 2.
        let nudge_dy = (req.nudge_dy_mm / 1000.0).clamp(-0.35, 0.35);
        let nudge_dz = (req.nudge_dz_mm / 1000.0).clamp(-0.35, 0.35);
        if active_scene_id.is_some() && !is_approaching && (nudge_dy.abs() > 1e-4 || nudge_dz.abs() > 1e-4) {
            for (_, pt) in &mut ik_report.actor_a_joints_2d {
                pt[0] += nudge_dy;
                pt[1] = (pt[1] + nudge_dz).max(0.0);
            }
        }

        // Place both rigs in world Y coordinates so Stage 1 walking hands off seamlessly into Stage 2.
        if init_y.abs() > 1e-4 {
            for (_, pt) in &mut ik_report.actor_a_joints_2d {
                pt[0] += init_y;
            }
            for (_, pt) in &mut ik_report.actor_b_joints_2d {
                pt[0] += init_y;
            }
        }

        frames.push(SimFrameView {
            tick,
            sim_time_sec: snap.sim_time_sec,
            active_node,
            posture,
            generation: current_gen,
            loaded_dicts: bridge.loaded_dict_count(),
            witness_active: witness_seen && active_scene_id.is_some(),
            combat_aborted,
            hit_flash,
            outfit_swapped,
            ik_weight,
            ik_report,
            commands: cmd_strings,
        });
    }

    Ok(SimResponse {
        scene_id,
        capture_radius_m,
        capture_radius_auto,
        frames,
        hash_a: format!("{:08x}", skel_a.hash & 0xFFFF_FFFF),
        hash_b: format!("{:08x}", skel_b.hash & 0xFFFF_FFFF),
        final_leaked_dicts: bridge.loaded_dict_count(),
        final_unclosed_outfits: bridge.unclosed_appearance_snapshots(),
        final_active_cameras: bridge.active_camera_count(),
        final_leaked_props: bridge.active_prop_count(),
    })
}

fn studio_base_dir(pack_path: &Path) -> PathBuf {
    if pack_path.is_file() {
        pack_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        pack_path.to_path_buf()
    }
}

fn collect_bclip_paths(root: &Path, dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_bclip_paths(root, &path, depth + 1, out);
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("bclip"))
        {
            if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_path_buf());
            }
        }
    }
}

pub fn handle_clips_api(pack_path: &Path) -> ClipListResponse {
    let base = studio_base_dir(pack_path);
    let mut rels = Vec::new();
    collect_bclip_paths(&base, &base, 0, &mut rels);
    rels.sort();

    let mut clips = Vec::new();
    for rel in rels {
        let full = base.join(&rel);
        if let Ok(clip) = Bclip::load_from_file(&full) {
            clips.push(ClipListItem {
                rel_path: rel.to_string_lossy().replace('\\', "/"),
                fps: clip.header.fps,
                frame_count: clip.header.frame_count,
                duration_ms: clip.header.duration_ms,
                bone_count: clip.header.bone_count,
                marker_count: clip.header.marker_count,
            });
        }
    }
    ClipListResponse { clips }
}

pub fn handle_clip_sample_api(
    pack_path: &Path,
    rel_path: &str,
    time_sec: f32,
) -> Result<ClipSampleResponse, String> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.starts_with('\\')
        || rel_path.contains("..")
    {
        return Err("invalid clip path".into());
    }
    let base = fs::canonicalize(studio_base_dir(pack_path))
        .map_err(|e| format!("failed to resolve base dir: {e}"))?;
    let candidate = fs::canonicalize(base.join(rel_path))
        .map_err(|e| format!("clip not found: {e}"))?;
    if !candidate.starts_with(&base) {
        return Err("clip path escapes pack directory".into());
    }
    let clip = Bclip::load_from_file(&candidate).map_err(|e| e.to_string())?;
    let track_names = clip
        .tracks
        .iter()
        .map(|t| {
            bone_id_to_name(t.bone_id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("bone_{}", t.bone_id))
        })
        .collect();
    let pose = clip.sample(time_sec);
    Ok(ClipSampleResponse {
        rel_path: rel_path.to_string(),
        fps: clip.header.fps,
        frame_count: clip.header.frame_count,
        duration_ms: clip.header.duration_ms,
        track_names,
        pose,
    })
}

#[derive(Debug, Serialize)]
pub struct LiveIpcStatusResponse {
    pub connected: bool,
    pub port: u16,
    pub status: Option<LiveSessionStatus>,
}

pub fn handle_live_status_api(port: u16) -> LiveIpcStatusResponse {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let timeout = std::time::Duration::from_millis(150);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return LiveIpcStatusResponse {
            connected: false,
            port,
            status: None,
        };
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if let Ok(req) = encode_ipc_line(&StudioIpcRequest::GetStatus) {
        if stream.write_all(&req).is_ok() {
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                if let Ok(StudioIpcResponse::Status(status)) =
                    decode_ipc_line::<StudioIpcResponse>(&line)
                {
                    return LiveIpcStatusResponse {
                        connected: true,
                        port,
                        status: Some(status),
                    };
                }
            }
        }
    }
    LiveIpcStatusResponse {
        connected: false,
        port,
        status: None,
    }
}

fn parse_query_param(raw_target: &str, key: &str) -> Option<String> {
    let query = raw_target.split_once('?')?.1;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const MAX_HTTP_LINE_BYTES: usize = 8 * 1024;

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    out: &mut String,
    max_bytes: usize,
) -> std::io::Result<bool> {
    out.clear();
    let n = reader.by_ref().take(max_bytes as u64 + 1).read_line(out)?;
    Ok(n <= max_bytes)
}

fn write_http(mut stream: TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
}

fn handle_connection(stream: TcpStream, pack_path: &Path) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(5)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    match read_bounded_line(&mut reader, &mut request_line, MAX_HTTP_LINE_BYTES) {
        Ok(true) if !request_line.is_empty() => {}
        Ok(true) | Err(_) => return,
        Ok(false) => {
            write_http(
                stream,
                "431 Request Header Fields Too Large",
                "text/plain",
                b"request line too large",
            );
            return;
        }
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("");
    let raw_target = parts.get(1).copied().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or(raw_target);

    let mut content_length = 0usize;
    let mut header_lines = 0usize;
    loop {
        header_lines += 1;
        if header_lines > 64 {
            write_http(stream, "431 Request Header Fields Too Large", "text/plain", b"too many headers");
            return;
        }
        let mut line = String::new();
        match read_bounded_line(&mut reader, &mut line, MAX_HTTP_LINE_BYTES) {
            Ok(true) => {
                if line.is_empty() || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            Ok(false) => {
                write_http(
                    stream,
                    "431 Request Header Fields Too Large",
                    "text/plain",
                    b"header line too large",
                );
                return;
            }
            Err(_) => {
                write_http(stream, "400 Bad Request", "text/plain", b"malformed headers");
                return;
            }
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = match v.trim().parse() {
                    Ok(n) => n,
                    Err(_) => {
                        write_http(stream, "400 Bad Request", "text/plain", b"invalid Content-Length");
                        return;
                    }
                };
            }
        }
    }

    if content_length > 1024 * 1024 {
        write_http(stream, "413 Payload Too Large", "text/plain", b"payload too large");
        return;
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        write_http(stream, "400 Bad Request", "text/plain", b"truncated body");
        return;
    }

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            write_http(stream, "200 OK", "text/html; charset=utf-8", STUDIO_HTML.as_bytes());
        }
        ("GET", "/api/pack") => {
            let resp = handle_pack_api(pack_path);
            let json = serde_json::to_vec(&resp).unwrap_or_default();
            write_http(stream, "200 OK", "application/json", &json);
        }
        ("GET", "/api/live-status") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(DEFAULT_STUDIO_IPC_PORT);
            let resp = handle_live_status_api(port);
            let json = serde_json::to_vec(&resp).unwrap_or_default();
            write_http(stream, "200 OK", "application/json", &json);
        }
        ("GET", "/api/clips") => {
            let resp = handle_clips_api(pack_path);
            let json = serde_json::to_vec(&resp).unwrap_or_default();
            write_http(stream, "200 OK", "application/json", &json);
        }
        ("GET", "/api/clip-sample") => {
            let rel = parse_query_param(raw_target, "path").unwrap_or_default();
            let t = parse_query_param(raw_target, "time")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            match handle_clip_sample_api(pack_path, &rel, t) {
                Ok(resp) => {
                    let json = serde_json::to_vec(&resp).unwrap_or_default();
                    write_http(stream, "200 OK", "application/json", &json);
                }
                Err(e) => write_http(stream, "400 Bad Request", "text/plain", e.as_bytes()),
            }
        }
        ("POST", "/api/ik") => match serde_json::from_slice::<IkRequest>(&body) {
            Ok(req) => {
                let json = serde_json::to_vec(&handle_ik_api(req)).unwrap_or_default();
                write_http(stream, "200 OK", "application/json", &json);
            }
            Err(e) => {
                write_http(stream, "400 Bad Request", "text/plain", e.to_string().as_bytes());
            }
        },
        ("POST", "/api/sim") => match serde_json::from_slice::<SimRequest>(&body) {
            Ok(req) => match handle_sim_api(pack_path, req) {
                Ok(resp) => {
                    let json = serde_json::to_vec(&resp).unwrap_or_default();
                    write_http(stream, "200 OK", "application/json", &json);
                }
                Err(e) => write_http(stream, "500 Internal Server Error", "text/plain", e.as_bytes()),
            },
            Err(e) => {
                write_http(stream, "400 Bad Request", "text/plain", e.to_string().as_bytes());
            }
        },
        _ => write_http(stream, "404 Not Found", "text/plain", b"not found"),
    }
}

pub fn cmd_studio(args: &[String]) -> ExitCode {
    let mut port: u16 = 7878;
    let mut pack = PathBuf::from("templates/sample-anim-pack/manifest.toml");
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--port" {
            port = args[i + 1].parse().unwrap_or(7878);
            i += 2;
        } else if args[i] == "--pack" {
            pack = PathBuf::from(&args[i + 1]);
            if pack.is_dir() && pack.join("manifest.toml").is_file() {
                pack.push("manifest.toml");
            }
            i += 2;
        } else if args[i] == "--packs-dir" {
            pack = PathBuf::from(&args[i + 1]);
            i += 2;
        } else {
            i += 1;
        }
    }

    let addr = format!("127.0.0.1:{port}");
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[backlot-cli studio] failed to bind {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };

    println!("[backlot-cli studio] Backlot Live Studio running at http://{addr}");
    println!("  Pack: {}", pack.display());
    println!("  Press Ctrl+C to stop.");

    for stream in listener.incoming().flatten() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handle_connection(stream, &pack);
        }));
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_ik_and_sample_scenes_return_valid_invariants() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        for scene_id in [
            "cqc_wall_pin",
            "cqc_punch_combo",
        ] {
            let sim = handle_sim_api(
                &pack,
                SimRequest {
                    scene_id: scene_id.into(),
                    hot_reload: true,
                    witness_alert: true,
                    combat_interrupt: true,
                    actor_a_cm: 196.0,
                    actor_b_cm: 152.0,
                    separation_m: 0.55,
                    max_knee_flex_deg: 48.0,
                    allow_pelvis_compensation: true,
                    intensity: 0.5,
                    nudge_dy_mm: 0.0,
                    nudge_dz_mm: 0.0,
                },
            )
            .unwrap();
            assert_eq!(sim.frames.len(), 180);
            assert_eq!(sim.final_leaked_dicts, 0, "dict leak in {scene_id}");
            assert_eq!(sim.final_unclosed_outfits, 0, "outfit leak in {scene_id}");
            assert_eq!(sim.final_active_cameras, 0, "camera leak in {scene_id}");
            assert_eq!(sim.final_leaked_props, 0, "prop leak in {scene_id}");
            assert!(
                sim.frames.iter().any(|f| f
                    .commands
                    .iter()
                    .any(|c| c.starts_with("SetCinematicCamera"))),
                "expected SetCinematicCamera in {scene_id}"
            );
            assert!(
                sim.frames.iter().any(|f| f
                    .commands
                    .iter()
                    .any(|c| c.starts_with("ClearCinematicCamera"))),
                "expected ClearCinematicCamera in {scene_id}"
            );
            // Standing foot on tick 1 must rest at heel height (~25mm), never float at 90mm.
            let foot_z = sim.frames[0].ik_report.actor_a_joints_2d[0].1[1];
            assert!(foot_z <= 0.035, "standing foot floated at {foot_z}m in {scene_id}");
            assert!(
                sim.frames.iter().all(|f| !f.ik_report.pole_flip_detected),
                "pole flip detected in {scene_id}"
            );
        }

        // Extreme stress test: 7'0" (213 cm) reaching 3'0" (91 cm) stays clamped & stable.
        let extreme = handle_ik_api(IkRequest {
            actor_a_cm: 213.0,
            actor_b_cm: 91.0,
            separation_m: 0.55,
            max_knee_flex_deg: 65.0,
            allow_pelvis_compensation: true,
        });
        assert!(extreme.report.foot_penetration_mm < 1.0);
        assert!(extreme.report.knee_flex_deg <= 65.5);
        assert!(!extreme.report.pole_flip_detected);
    }

    #[test]
    fn studio_multi_pack_dir_aggregates_packs_and_simulates_without_leaks() {
        let packs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../templates");

        let pack_status = handle_pack_api(&packs_dir);
        assert!(pack_status.ok, "multi-pack lint must pass: {pack_status:?}");
        assert!(
            pack_status.pack_id.contains("acme.grappling-core")
                && pack_status.pack_id.contains("acme.combat-overrides"),
            "expected both packs in pack_id, got {}",
            pack_status.pack_id
        );
        assert!(
            pack_status.scenes.iter().any(|s| s.id == "cqc_wall_pin")
                && pack_status.scenes.iter().any(|s| s.id == "cqc_punch_combo"),
            "expected aggregated scenes from base pack"
        );

        let sim = handle_sim_api(
            &packs_dir,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                hot_reload: true,
                witness_alert: true,
                combat_interrupt: false,
                actor_a_cm: 196.0,
                actor_b_cm: 152.0,
                separation_m: 0.55,
                max_knee_flex_deg: 48.0,
                allow_pelvis_compensation: true,
                intensity: 0.5,
                nudge_dy_mm: 0.0,
                nudge_dz_mm: 0.0,
            },
        )
        .unwrap();

        assert_eq!(sim.frames.len(), 180);
        assert_eq!(sim.final_leaked_dicts, 0, "dict leak in multi-pack sim");
        assert_eq!(sim.final_unclosed_outfits, 0, "outfit leak in multi-pack sim");
        assert_eq!(sim.final_active_cameras, 0, "camera leak in multi-pack sim");
        assert_eq!(sim.final_leaked_props, 0, "prop leak in multi-pack sim");
        assert!(
            sim.frames.iter().any(|f| f.generation == 2),
            "expected hot-reload generation 2 in multi-pack sim"
        );
    }

    #[test]
    fn read_bounded_line_enforces_limit_on_terminated_and_unterminated_lines() {
        let mut cur = std::io::Cursor::new(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n".as_slice());
        let mut line = String::new();
        assert!(read_bounded_line(&mut cur, &mut line, MAX_HTTP_LINE_BYTES).unwrap());
        assert_eq!(line, "GET / HTTP/1.1\r\n");
        assert!(read_bounded_line(&mut cur, &mut line, MAX_HTTP_LINE_BYTES).unwrap());
        assert_eq!(line, "Host: localhost\r\n");
        assert!(read_bounded_line(&mut cur, &mut line, MAX_HTTP_LINE_BYTES).unwrap());
        assert_eq!(line, "\r\n");

        // Exact limit including newline succeeds.
        let exact = format!("{}\n", "a".repeat(15));
        let mut cur_exact = std::io::Cursor::new(exact.as_bytes());
        assert!(read_bounded_line(&mut cur_exact, &mut line, 16).unwrap());
        assert_eq!(line.len(), 16);

        // Terminated line exceeding limit is rejected.
        let over_term = format!("{}\n", "a".repeat(16));
        let mut cur_over_term = std::io::Cursor::new(over_term.as_bytes());
        assert!(!read_bounded_line(&mut cur_over_term, &mut line, 16).unwrap());

        // Giant unterminated line stops at max_bytes + 1 and is rejected.
        let giant = vec![b'X'; MAX_HTTP_LINE_BYTES * 4];
        let mut cur_giant = std::io::Cursor::new(giant.as_slice());
        assert!(!read_bounded_line(&mut cur_giant, &mut line, MAX_HTTP_LINE_BYTES).unwrap());
        assert!(line.len() <= MAX_HTTP_LINE_BYTES + 1);
    }

    #[test]
    fn studio_clip_inspector_discovers_samples_and_rejects_traversal() {
        use backlot_stage::{BclipFlags, BclipHeader, BclipTrack};

        let dir = std::env::temp_dir().join(format!(
            "backlot_studio_clip_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let clips_dir = dir.join("clips");
        fs::create_dir_all(&clips_dir).unwrap();

        let clip = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::empty(),
                fps: 1,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: hash_canonical_str("studio_demo_clip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 11816,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.5, 0.0]]),
                rotations: Some(vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, 1.0]]),
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        fs::write(clips_dir.join("demo.bclip"), clip.to_bytes()).unwrap();

        let list = handle_clips_api(&dir);
        assert_eq!(list.clips.len(), 1);
        assert_eq!(list.clips[0].rel_path, "clips/demo.bclip");

        let sample = handle_clip_sample_api(&dir, "clips/demo.bclip", 0.5).unwrap();
        assert_eq!(sample.track_names, vec!["SKEL_Pelvis"]);
        assert_eq!(sample.pose.bone_poses.len(), 1);
        let tr = sample.pose.bone_poses[0].local_translation.unwrap();
        assert!((tr[1] - 0.25).abs() < 0.01);

        assert!(handle_clip_sample_api(&dir, "../etc/passwd", 0.0).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn studio_living_world_scenes_animate_smoothly_without_snaps() {
        let packs_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/living-world/packs");

        for scene_id in ["street_greeting_favor", "tense_confrontation"] {
            let sim = handle_sim_api(
                &packs_dir,
                SimRequest {
                    scene_id: scene_id.into(),
                    hot_reload: true,
                    witness_alert: true,
                    combat_interrupt: false,
                    actor_a_cm: 196.0,
                    actor_b_cm: 152.0,
                    separation_m: 0.55,
                    max_knee_flex_deg: 48.0,
                    allow_pelvis_compensation: true,
                    intensity: 0.5,
                    nudge_dy_mm: 0.0,
                    nudge_dz_mm: 0.0,
                },
            )
            .unwrap();

            assert_eq!(sim.frames.len(), 180);
            assert_eq!(sim.final_leaked_dicts, 0, "dict leak in {scene_id}");
            assert_eq!(sim.final_unclosed_outfits, 0, "outfit leak in {scene_id}");
            assert_eq!(sim.final_active_cameras, 0, "camera leak in {scene_id}");
            assert_eq!(sim.final_leaked_props, 0, "prop leak in {scene_id}");

            let mut prev_hand: Option<[f32; 2]> = None;
            let mut max_step = 0.0_f32;
            let mut greet_min_y = f32::INFINITY;
            let mut greet_max_y = f32::NEG_INFINITY;
            let mut greet_min_z = f32::INFINITY;
            let mut greet_max_z = f32::NEG_INFINITY;

            for f in &sim.frames {
                assert!(
                    !f.ik_report.pole_flip_detected,
                    "pole flip in {scene_id} tick {}",
                    f.tick
                );
                assert!(
                    !f.ik_report.hyperextension_clamped,
                    "hyperextension clamped in {scene_id} tick {}",
                    f.tick
                );

                let hand = f
                    .ik_report
                    .actor_a_joints_2d
                    .iter()
                    .find(|(name, _)| name == "hand")
                    .map(|(_, pt)| *pt)
                    .expect("actor_a hand joint");

                if let Some(prev) = prev_hand {
                    let step = (hand[0] - prev[0]).hypot(hand[1] - prev[1]);
                    max_step = max_step.max(step);
                }
                prev_hand = Some(hand);

                if scene_id == "street_greeting_favor" && f.active_node == "greet_nod" {
                    assert!(
                        hand[0] < 0.43,
                        "greeting hand touched actor B at y={} on tick {}",
                        hand[0],
                        f.tick
                    );
                    greet_min_y = greet_min_y.min(hand[0]);
                    greet_max_y = greet_max_y.max(hand[0]);
                    greet_min_z = greet_min_z.min(hand[1]);
                    greet_max_z = greet_max_z.max(hand[1]);
                }
            }

            assert!(
                max_step < 0.07,
                "single-tick hand snap in {scene_id}: max_step={max_step:.4}m"
            );

            if scene_id == "street_greeting_favor" {
                assert!(
                    greet_max_y - greet_min_y > 0.05,
                    "greet_nod hand Y did not animate: {}..{}",
                    greet_min_y,
                    greet_max_y
                );
                assert!(
                    greet_max_z - greet_min_z > 0.20,
                    "greet_nod hand Z did not animate: {}..{}",
                    greet_min_z,
                    greet_max_z
                );
            }
        }
    }
}
