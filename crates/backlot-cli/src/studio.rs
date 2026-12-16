use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

use backlot_bridge::{
    bone_id_to_name, bone_name_to_id, default_biped_local_bones, hash_canonical_str,
    ipc::{
        LiveBootSelfTestSummary, LiveLogEntry, LivePerfSummary, LivePluginProfileEntry,
        LiveStreamingSnapshot, LiveTelemetryPayload,
    },
    ActorStateFlags, AnchorSnapshot, BodyBuild, BonePoseOverride, DumpKind, EntityHandle,
    GameBridge, LimbSlot, LiveSessionStatus, LiveWorldSummary, MockBridge, SceneCommand,
    SkeletonMetrics, StampedCommand, StudioIpcRequest, StudioIpcResponse, TransformPod,
    WearableFlags, WitnessEvent, WorldSnapshot, DEFAULT_STUDIO_IPC_PORT,
};
use backlot_cast::{ActorSim, CustomMeterState, SimProposal};
use backlot_stage::{
    apply_contact_rules_to_expected, audit_pack_set, audit_scene,
    body_proxy::{limb_part_names, target_bone_or_socket_to_proxy_parts},
    build_actor_torso_ellipsoids_with_directional, check_actor_pair_penetrations,
    compute_pair_capture_radius_m, compute_region_surface_clearance_with_context_m,
    discover_manifest_paths, evaluate_actor_rig_pose_with_layers, extract_foot_lock_curve,
    is_posture_foot_lock_eligible, lint_manifest, lint_pack_set, load_packs_quarantined,
    manifest::{
        ActionWindowKind, ContactAnchorKind, EdgeSpec, IkLimb, IkTargetKind, NodeSpec,
        PackManifest, PostureState, SceneSpec, SocketSpec,
    },
    parse_manifest_toml, posture_base_pose_overrides, resolve_active_override,
    resolve_node_contact_rules, resolve_scene_profile, sample_corridor_hermite_spline,
    sample_weight_curve, solve_pair_alignment_probe, ActorBodyVolume, ActorRigPose,
    AlignmentNudge, AlignmentNudgeStore, AlignmentProbeReport, AuditBudgets, AuditConfig,
    AuditMatrixMode, AuditReport, AuditSceneProfile, Bclip, BclipFlags, BclipLibrary, BclipMarker,
    BodyMetricsMmSpec, ConditionalLayerRunner, CorridorContactTelemetry, DirectionalBodyMetricsMm,
    ExpectedContact, FootLockCache, FootLockCurve, GarmentRefitMode, LintIssue, LintSeverity,
    LiveFootChannel, ManifestManager, ManifestSnapshot, NudgeKey, PenetrationSample,
    PhaseWarpProfile, PoseOverrideLayer, QuarantinedPack, RootMotionSample, SampledClipPose,
    ScenePhase, SceneRunner,
};
use serde::{Deserialize, Serialize};

#[path = "studio_prop_tracks.rs"]
mod studio_prop_tracks;
const STUDIO_HTML: &str = include_str!("studio_ui.html");
const MAX_CONCURRENT_HTTP_WORKERS: usize = 32;
const NUDGE_STORE_FILENAME: &str = ".backlot_studio_nudges.json";

#[derive(Debug, Default, Deserialize)]
pub struct IkRequest {
    pub actor_a_cm: f32,
    pub actor_b_cm: f32,
    #[serde(default)]
    pub actor_a_build: BodyBuild,
    #[serde(default)]
    pub actor_b_build: BodyBuild,
    #[serde(default)]
    pub actor_a_refit_mode: GarmentRefitMode,
    #[serde(default)]
    pub actor_b_refit_mode: GarmentRefitMode,
    #[serde(default)]
    pub actor_a_directional_mm: Option<BodyMetricsMmSpec>,
    #[serde(default)]
    pub actor_b_directional_mm: Option<BodyMetricsMmSpec>,
    pub separation_m: f32,
    pub max_knee_flex_deg: f32,
    pub allow_pelvis_compensation: bool,
}

#[derive(Debug, Serialize)]
pub struct IkResponse {
    pub report: AlignmentProbeReport,
    pub hash_a: String,
    pub hash_b: String,
    pub poses: Vec<ActorRigPose>,
    pub volumes: Vec<ActorBodyVolume>,
    pub penetrations: Vec<PenetrationSample>,
    pub directional_a: DirectionalBodyMetricsMm,
    pub directional_b: DirectionalBodyMetricsMm,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SimRequest {
    pub scene_id: String,
    pub hot_reload: bool,
    pub witness_alert: bool,
    pub combat_interrupt: bool,
    pub actor_a_cm: f32,
    pub actor_b_cm: f32,
    pub actor_a_build: BodyBuild,
    pub actor_b_build: BodyBuild,
    #[serde(default)]
    pub actor_a_refit_mode: GarmentRefitMode,
    #[serde(default)]
    pub actor_b_refit_mode: GarmentRefitMode,
    #[serde(default)]
    pub actor_a_directional_mm: Option<BodyMetricsMmSpec>,
    #[serde(default)]
    pub actor_b_directional_mm: Option<BodyMetricsMmSpec>,
    pub separation_m: f32,
    pub max_knee_flex_deg: f32,
    pub allow_pelvis_compensation: bool,
    pub intensity: f32,
    pub nudge_dx_mm: f32,
    pub nudge_dy_mm: f32,
    pub nudge_dz_mm: f32,
    pub nudge_yaw_deg: f32,
    pub start_node: Option<String>,
    pub trigger_inputs: Vec<(u64, String, String)>,
    pub trigger_action: Option<String>,
    pub actor_a_stamina: Option<f32>,
    pub actor_b_stamina: Option<f32>,
    pub actor_a_tags: Vec<String>,
    pub actor_b_tags: Vec<String>,
    pub actor_a_wearables: Vec<String>,
    pub actor_b_wearables: Vec<String>,
    pub weather: Option<String>,
    pub wanted_level: Option<u8>,
    pub anchor_kind: Option<String>,
    #[serde(default)]
    pub phase_warp: Option<String>,
    #[serde(default)]
    pub spring_bone_scale: Option<f32>,
}

impl Default for SimRequest {
    fn default() -> Self {
        Self {
            scene_id: default_scene_id(),
            hot_reload: false,
            witness_alert: false,
            combat_interrupt: false,
            actor_a_cm: default_a_cm(),
            actor_b_cm: default_b_cm(),
            actor_a_build: BodyBuild::Average,
            actor_b_build: BodyBuild::Average,
            actor_a_refit_mode: GarmentRefitMode::Natural,
            actor_b_refit_mode: GarmentRefitMode::Natural,
            actor_a_directional_mm: None,
            actor_b_directional_mm: None,
            separation_m: default_sep(),
            max_knee_flex_deg: default_knee(),
            allow_pelvis_compensation: true,
            intensity: default_intensity(),
            nudge_dx_mm: 0.0,
            nudge_dy_mm: 0.0,
            nudge_dz_mm: 0.0,
            nudge_yaw_deg: 0.0,
            start_node: None,
            trigger_inputs: Vec::new(),
            trigger_action: None,
            actor_a_stamina: None,
            actor_b_stamina: None,
            actor_a_tags: Vec::new(),
            actor_b_tags: Vec::new(),
            actor_a_wearables: Vec::new(),
            actor_b_wearables: Vec::new(),
            weather: None,
            wanted_level: None,
            anchor_kind: None,
            phase_warp: None,
            spring_bone_scale: None,
        }
    }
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
fn default_intensity() -> f32 {
    0.5
}

#[derive(Debug, Clone, Serialize)]
pub struct ActiveWindowInfo {
    pub kind: String,
    pub role: String,
    pub input_action: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnchorView {
    pub anchor_id: u64,
    pub kind: String,
    pub center: [f32; 3],
    pub rotation: [f32; 4],
    pub half_extents: [f32; 3],
}

#[derive(Debug, Clone, Serialize)]
pub struct SimOverrideHit {
    pub tick: u64,
    pub node_id: String,
    pub override_id: String,
    pub priority: u8,
    pub facial_expression: Option<String>,
    pub camera_hint: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SimLayerCandidateView {
    pub pack_id: String,
    pub layer_id: String,
    pub slot: String,
    pub priority: u8,
    pub matched: bool,
    pub selected: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SimActorLayerTraceView {
    pub role: String,
    pub yielded_to_scene: bool,
    pub effective_tags: Vec<String>,
    pub active_layers: Vec<String>,
    pub candidates: Vec<SimLayerCandidateView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CorridorWaypointView {
    pub depth_m: f32,
    pub position: [f32; 3],
    pub radius_m: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct CorridorOverlayView {
    pub socket: String,
    pub role: String,
    pub entry_world: [f32; 3],
    pub rotation: [f32; 4],
    pub inward_normal: [f32; 3],
    pub entry_radius_m: f32,
    pub min_depth_m: f32,
    pub max_depth_m: f32,
    pub aim_angle_deg: f32,
    pub hold_aim_angle_deg: f32,
    pub spline_points: Vec<[f32; 3]>,
    pub waypoints: Vec<CorridorWaypointView>,
}

#[derive(Debug, Deserialize)]
pub struct ExportBodyProfileRequest {
    #[serde(default = "default_a_cm")]
    pub height_cm: f32,
    #[serde(default)]
    pub build: BodyBuild,
    #[serde(default)]
    pub refit_mode: GarmentRefitMode,
    #[serde(default)]
    pub directional_mm: Option<BodyMetricsMmSpec>,
    #[serde(default)]
    pub body_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ExportBodyProfileResponse {
    pub ok: bool,
    pub filename: String,
    pub body_id: String,
    pub toml: String,
    pub lint_issues: Vec<LintIssue>,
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
    pub poses: Vec<ActorRigPose>,
    pub volumes: Vec<ActorBodyVolume>,
    pub penetrations: Vec<PenetrationSample>,
    pub active_windows: Vec<String>,
    pub active_window_actions: Vec<ActiveWindowInfo>,
    pub active_keyframes: Vec<String>,
    pub active_override: Option<String>,
    pub anchor_kind: Option<String>,
    pub effective_separation_m: f32,
    #[serde(default)]
    pub corridor_telemetry: BTreeMap<String, CorridorContactTelemetry>,
    #[serde(default)]
    pub foot_lock_l: f32,
    #[serde(default)]
    pub foot_lock_r: f32,
    #[serde(default)]
    pub corridor_overlays: Vec<CorridorOverlayView>,
}

#[derive(Debug, Serialize)]
pub struct SimResponse {
    pub scene_id: String,
    pub full_scene_id: String,
    pub pack_id: String,
    pub capture_radius_m: f32,
    pub capture_radius_auto: bool,
    pub anchor: Option<AnchorView>,
    pub frames: Vec<SimFrameView>,
    pub hash_a: String,
    pub hash_b: String,
    pub directional_a: DirectionalBodyMetricsMm,
    pub directional_b: DirectionalBodyMetricsMm,
    pub final_leaked_dicts: usize,
    pub final_unclosed_outfits: usize,
    pub final_active_cameras: usize,
    pub final_leaked_props: usize,
    pub active_overrides: Vec<SimOverrideHit>,
    pub layer_traces: Vec<SimActorLayerTraceView>,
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

#[derive(Debug, Clone, Serialize)]
pub struct ClipFlagsView {
    pub bits: u16,
    pub looping: bool,
    pub has_root_motion: bool,
    pub additive: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClipBoneSampleSummary {
    pub bone_id: u16,
    pub bone_name: String,
    pub translation: Option<[f32; 3]>,
    pub rotation: Option<[f32; 4]>,
    pub weight: f32,
}

#[derive(Debug, Serialize)]
pub struct ClipSampleResponse {
    pub rel_path: String,
    pub fps: u16,
    pub frame_count: u32,
    pub duration_ms: u32,
    pub sampled_frame: u32,
    pub flags: ClipFlagsView,
    pub markers: Vec<BclipMarker>,
    pub root_motion_delta: Option<RootMotionSample>,
    pub bone_samples: Vec<ClipBoneSampleSummary>,
    pub track_names: Vec<String>,
    pub pose: SampledClipPose,
    pub foot_lock: FootLockCurve,
}

#[derive(Debug, Serialize)]
pub struct PackSceneWindowEntry {
    pub node_id: String,
    pub kind: ActionWindowKind,
    pub role: String,
    pub start_sec: f32,
    pub end_sec: f32,
    pub input_action: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct PackSceneEntry {
    pub id: String,
    pub full_id: String,
    pub pack_id: String,
    pub display_name: String,
    pub entry_node: String,
    pub allowed_anchors: Vec<String>,
    pub roles: Vec<String>,
    pub nodes: Vec<NodeSpec>,
    pub edges: Vec<EdgeSpec>,
    pub windows: Vec<PackSceneWindowEntry>,
}

#[derive(Debug, Serialize)]
pub struct PackSummaryEntry {
    pub id: String,
    pub version: String,
    pub name: String,
    pub scenes_count: usize,
    pub overrides_count: usize,
    pub distributions_count: usize,
    pub anim_layers_count: usize,
    pub bone_masks_count: usize,
}

#[derive(Debug, Serialize)]
pub struct PackStatusResponse {
    pub mtime_ms: u64,
    pub ok: bool,
    pub pack_id: String,
    pub pack_version: String,
    pub ipc_port: u16,
    pub scenes: Vec<PackSceneEntry>,
    pub parse_error: Option<String>,
    pub issues: Vec<LintIssue>,
    pub quarantined_packs: Vec<QuarantinedPack>,
    pub overrides_count: usize,
    pub distributions_count: usize,
    pub anim_layers_count: usize,
    pub bone_masks_count: usize,
    pub override_targets: Vec<String>,
    pub packs: Vec<PackSummaryEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AuditRequest {
    pub mode: AuditMatrixMode,
    pub profile: AuditSceneProfile,
    pub scene_id: Option<String>,
    pub budgets: Option<AuditBudgets>,
    pub capture_keyframes: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SaveNudgeRequest {
    pub scene_id: String,
    pub actor_a_cm: Option<f32>,
    pub actor_b_cm: Option<f32>,
    pub actor_a_build: Option<BodyBuild>,
    pub actor_b_build: Option<BodyBuild>,
    pub skel_a: Option<u64>,
    pub skel_b: Option<u64>,
    pub dx_mm: f32,
    pub dy_mm: f32,
    pub dz_mm: f32,
    pub yaw_deg: f32,
    pub push_ipc: bool,
    pub ipc_port: Option<u16>,
}

#[derive(Debug, Serialize)]
pub struct NudgePayload {
    pub dx_mm: f32,
    pub dy_mm: f32,
    pub dz_mm: f32,
    pub yaw_deg: f32,
}

#[derive(Debug, Serialize)]
pub struct GetNudgeResponse {
    pub path: String,
    pub count: usize,
    pub found: bool,
    pub scene_hash: u64,
    pub skel_a: u64,
    pub skel_b: u64,
    pub nudge: NudgePayload,
}

#[derive(Debug, Serialize)]
pub struct SaveNudgeResponse {
    pub ok: bool,
    pub path: String,
    pub count: usize,
    pub scene_hash: u64,
    pub skel_a: u64,
    pub skel_b: u64,
    pub nudge: NudgePayload,
    pub ipc_forwarded: bool,
    pub ipc_error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveIpcStatusResponse {
    pub connected: bool,
    pub port: u16,
    pub status: Option<LiveSessionStatus>,
}

#[derive(Debug, Serialize)]
pub struct LiveSnapshotApiResponse {
    pub connected: bool,
    pub port: u16,
    pub snapshot: Option<LiveWorldSummary>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LiveDumpRequest {
    pub kind: DumpKind,
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Debug, Serialize)]
pub struct LiveDumpResponse {
    pub ok: bool,
    pub port: u16,
    pub dump: DumpKind,
    pub output_path: String,
}

#[derive(Debug, Serialize)]
pub struct LiveTelemetryApiResponse {
    pub connected: bool,
    pub port: u16,
    pub telemetry: Option<LiveTelemetryPayload>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveSelfTestApiResponse {
    pub connected: bool,
    pub port: u16,
    pub selftest: Option<LiveBootSelfTestSummary>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveProfilerApiResponse {
    pub connected: bool,
    pub port: u16,
    pub summary: Option<LivePerfSummary>,
    pub plugins: Vec<LivePluginProfileEntry>,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveLogsApiResponse {
    pub connected: bool,
    pub port: u16,
    pub entries: Vec<LiveLogEntry>,
    pub latest_seq: u64,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct LiveStreamingApiResponse {
    pub connected: bool,
    pub port: u16,
    pub streaming: Option<LiveStreamingSnapshot>,
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LiveJumpRequest {
    pub scene_id: u64,
    pub node_id: String,
    #[serde(default)]
    pub match_mode: u8,
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Debug, Default, Deserialize)]
pub struct LiveReloadRequest {
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Debug, Deserialize)]
pub struct LiveGarmentRequest {
    pub actor_raw: u64,
    pub slot: u8,
    pub state: u8,
    #[serde(default)]
    pub port: Option<u16>,
}

#[derive(Debug, Serialize)]
pub struct LiveActionResponse {
    pub ok: bool,
    pub port: u16,
    pub message: String,
}

#[derive(Debug)]
struct LoadedStudioPacks {
    packs: Vec<PackManifest>,
    pack_base_dirs: BTreeMap<String, PathBuf>,
    latest_mtime_ms: u64,
    quarantined: Vec<QuarantinedPack>,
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

fn file_mtime_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn latest_bclip_mtime_in_dir(dir: &Path, depth: usize) -> u64 {
    if depth > 3 || !dir.is_dir() {
        return 0;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut best = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            best = best.max(latest_bclip_mtime_in_dir(&path, depth + 1));
        } else if ft.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("bclip"))
        {
            best = best.max(file_mtime_ms(&path));
        }
    }
    best
}

fn load_studio_packs_with_dirs(pack_path: &Path) -> Result<LoadedStudioPacks, String> {
    if pack_path.is_file() || pack_path.join("manifest.toml").is_file() {
        let manifest_path = if pack_path.is_dir() {
            pack_path.join("manifest.toml")
        } else {
            pack_path.to_path_buf()
        };
        let base_dir = manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let text = fs::read_to_string(&manifest_path)
            .map_err(|e| format!("failed to read manifest: {e}"))?;
        let manifest =
            parse_manifest_toml(&text).map_err(|e| format!("failed to parse manifest: {e}"))?;
        let mut pack_base_dirs = BTreeMap::new();
        pack_base_dirs.insert(manifest.pack.id.clone(), base_dir.clone());
        let latest_mtime_ms =
            file_mtime_ms(&manifest_path).max(latest_bclip_mtime_in_dir(&base_dir, 0));
        return Ok(LoadedStudioPacks {
            packs: vec![manifest],
            pack_base_dirs,
            latest_mtime_ms,
            quarantined: Vec::new(),
        });
    }

    let q = load_packs_quarantined(pack_path)
        .map_err(|issue| format!("[{}] {}", issue.code, issue.message))?;

    let mut latest_mtime_ms = q.loaded.latest_mtime_ms;
    let mut pack_base_dirs = BTreeMap::new();
    for (pack, mpath) in q.loaded.packs.iter().zip(q.loaded.manifest_paths.iter()) {
        let base_dir = mpath
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| pack_path.to_path_buf());
        latest_mtime_ms = latest_mtime_ms.max(latest_bclip_mtime_in_dir(&base_dir, 0));
        pack_base_dirs.insert(pack.pack.id.clone(), base_dir);
    }
    for qp in &q.quarantined {
        latest_mtime_ms = latest_mtime_ms.max(file_mtime_ms(&qp.path));
    }

    Ok(LoadedStudioPacks {
        packs: q.loaded.packs,
        pack_base_dirs,
        latest_mtime_ms,
        quarantined: q.quarantined,
    })
}

fn load_bclip_library_for_packs(
    packs: &[PackManifest],
    pack_base_dirs: &BTreeMap<String, PathBuf>,
) -> BclipLibrary {
    let mut lib = BclipLibrary::new();
    for pack in packs {
        let Some(base_dir) = pack_base_dirs.get(&pack.pack.id) else {
            continue;
        };
        let clips_dir = pack.assets.clips_dir.as_deref().unwrap_or("clips");
        let _ = lib.load_dir_for_pack(&pack.pack.id, base_dir, clips_dir);

        let Ok(canon_base) = fs::canonicalize(base_dir) else {
            continue;
        };
        let mut try_load_rel = |rel: &str| {
            if rel.is_empty()
                || rel.starts_with('/')
                || rel.starts_with('\\')
                || rel.contains("..")
            {
                return;
            }
            if lib.get_for_pack(Some(&pack.pack.id), rel).is_some() {
                return;
            }
            if let Ok(canon_file) = fs::canonicalize(canon_base.join(rel)) {
                if canon_file.starts_with(&canon_base) {
                    if let Ok(clip) = Bclip::load_from_file(&canon_file) {
                        lib.insert_for_pack(&pack.pack.id, rel, Arc::new(clip));
                    }
                }
            }
        };

        for scene in &pack.scenes {
            for node in &scene.nodes {
                for clip in &node.clips {
                    if let Some(bp) = clip.bclip_path.as_deref() {
                        try_load_rel(bp);
                    }
                }
            }
        }
        for ov in &pack.overrides {
            for clip in &ov.clip_replacements {
                if let Some(bp) = clip.bclip_path.as_deref() {
                    try_load_rel(bp);
                }
            }
        }
        for layer in &pack.anim_layers {
            if let Some(bp) = layer.bclip_path.as_deref() {
                try_load_rel(bp);
            }
        }
    }
    lib
}

fn resolve_scene_in_packs<'a>(
    packs: &'a [PackManifest],
    requested_scene_id: &str,
) -> Result<(&'a PackManifest, &'a SceneSpec), String> {
    if packs.iter().all(|p| p.scenes.is_empty()) {
        return Err("pack defines no scenes (override/layer-only pack)".into());
    }

    if let Some((req_pack, req_scene)) = requested_scene_id.split_once(':') {
        return packs
            .iter()
            .filter(|p| p.pack.id == req_pack)
            .find_map(|p| p.scenes.iter().find(|s| s.id == req_scene).map(|s| (p, s)))
            .ok_or_else(|| format!("unknown scene_id `{requested_scene_id}`"));
    }

    packs
        .iter()
        .find_map(|p| {
            p.scenes
                .iter()
                .find(|s| s.id == requested_scene_id)
                .map(|s| (p, s))
        })
        .ok_or_else(|| format!("unknown scene_id `{requested_scene_id}`"))
}

fn build_pack_scene_entries(packs: &[PackManifest]) -> Vec<PackSceneEntry> {
    let mut scenes = Vec::new();
    for m in packs {
        for s in &m.scenes {
            let mut windows = Vec::new();
            for node in &s.nodes {
                for w in &node.windows {
                    windows.push(PackSceneWindowEntry {
                        node_id: node.id.clone(),
                        kind: w.kind,
                        role: w.role.clone(),
                        start_sec: w.start_sec,
                        end_sec: w.end_sec,
                        input_action: w.input_action.clone(),
                    });
                }
            }
            scenes.push(PackSceneEntry {
                id: s.id.clone(),
                full_id: format!("{}:{}", m.pack.id, s.id),
                pack_id: m.pack.id.clone(),
                display_name: s.display_name.clone(),
                entry_node: s.entry_node.clone(),
                allowed_anchors: s.allowed_anchors.clone(),
                roles: s.roles.iter().map(|r| r.slot.clone()).collect(),
                nodes: s.nodes.clone(),
                edges: s.edges.clone(),
                windows,
            });
        }
    }
    scenes
}

fn build_pack_summaries(packs: &[PackManifest]) -> Vec<PackSummaryEntry> {
    packs
        .iter()
        .map(|p| PackSummaryEntry {
            id: p.pack.id.clone(),
            version: p.pack.version.clone(),
            name: p.pack.name.clone(),
            scenes_count: p.scenes.len(),
            overrides_count: p.overrides.len(),
            distributions_count: p.distributions.len(),
            anim_layers_count: p.anim_layers.len(),
            bone_masks_count: p.bone_masks.len(),
        })
        .collect()
}

fn build_override_targets(packs: &[PackManifest]) -> Vec<String> {
    let mut out = Vec::new();
    for p in packs {
        for ov in &p.overrides {
            out.push(format!(
                "{} -> {} / {} (prio {})",
                ov.id, ov.target_scene, ov.target_node, ov.priority
            ));
        }
    }
    out
}

pub fn handle_pack_api(pack_path: &Path) -> PackStatusResponse {
    handle_pack_api_with_ipc(pack_path, DEFAULT_STUDIO_IPC_PORT)
}

fn handle_pack_api_with_ipc(pack_path: &Path, ipc_port: u16) -> PackStatusResponse {
    if pack_path.is_file() || pack_path.join("manifest.toml").is_file() {
        let single_path = if pack_path.is_dir() {
            pack_path.join("manifest.toml")
        } else {
            pack_path.to_path_buf()
        };
        let base_dir = studio_base_dir(&single_path);
        let mtime_ms = file_mtime_ms(&single_path).max(latest_bclip_mtime_in_dir(&base_dir, 0));

        let text = match fs::read_to_string(&single_path) {
            Ok(t) => t,
            Err(e) => {
                return PackStatusResponse {
                    mtime_ms,
                    ok: false,
                    pack_id: "<unreadable>".into(),
                    pack_version: "0.0.0".into(),
                    ipc_port,
                    scenes: Vec::new(),
                    parse_error: Some(e.to_string()),
                    issues: Vec::new(),
                    quarantined_packs: Vec::new(),
                    overrides_count: 0,
                    distributions_count: 0,
                    anim_layers_count: 0,
                    bone_masks_count: 0,
                    override_targets: Vec::new(),
                    packs: Vec::new(),
                };
            }
        };

        return match parse_manifest_toml(&text) {
            Ok(m) => {
                let issues = lint_manifest(&m);
                let ok = issues.iter().all(|i| i.severity != LintSeverity::Error);
                let slice = std::slice::from_ref(&m);
                let scenes = build_pack_scene_entries(slice);
                let pack_summaries = build_pack_summaries(slice);
                let override_targets = build_override_targets(slice);
                PackStatusResponse {
                    mtime_ms,
                    ok,
                    pack_id: m.pack.id.clone(),
                    pack_version: m.pack.version.clone(),
                    ipc_port,
                    scenes,
                    parse_error: None,
                    issues,
                    quarantined_packs: Vec::new(),
                    overrides_count: m.overrides.len(),
                    distributions_count: m.distributions.len(),
                    anim_layers_count: m.anim_layers.len(),
                    bone_masks_count: m.bone_masks.len(),
                    override_targets,
                    packs: pack_summaries,
                }
            }
            Err(e) => PackStatusResponse {
                mtime_ms,
                ok: false,
                pack_id: "<parse-error>".into(),
                pack_version: "0.0.0".into(),
                ipc_port,
                scenes: Vec::new(),
                parse_error: Some(e.to_string()),
                issues: Vec::new(),
                quarantined_packs: Vec::new(),
                overrides_count: 0,
                distributions_count: 0,
                anim_layers_count: 0,
                bone_masks_count: 0,
                override_targets: Vec::new(),
                packs: Vec::new(),
            },
        };
    }

    match load_studio_packs_with_dirs(pack_path) {
        Ok(loaded) => {
            if loaded.packs.is_empty() && loaded.quarantined.is_empty() {
                let mtime_ms = discover_manifest_paths(pack_path)
                    .map(|paths| paths.iter().map(|p| file_mtime_ms(p)).max().unwrap_or(0))
                    .unwrap_or(0);
                return PackStatusResponse {
                    mtime_ms,
                    ok: false,
                    pack_id: "<empty-dir>".into(),
                    pack_version: "0.0.0".into(),
                    ipc_port,
                    scenes: Vec::new(),
                    parse_error: Some("no `manifest.toml` files found in pack directory".into()),
                    issues: Vec::new(),
                    quarantined_packs: Vec::new(),
                    overrides_count: 0,
                    distributions_count: 0,
                    anim_layers_count: 0,
                    bone_masks_count: 0,
                    override_targets: Vec::new(),
                    packs: Vec::new(),
                };
            }

            let mut issues = if loaded.packs.is_empty() {
                Vec::new()
            } else {
                lint_pack_set(&loaded.packs)
            };
            for qp in &loaded.quarantined {
                for qi in &qp.issues {
                    issues.push(LintIssue {
                        code: qi.code,
                        severity: LintSeverity::Error,
                        field: qi
                            .pack_id
                            .clone()
                            .or_else(|| qi.path.clone())
                            .unwrap_or_else(|| qp.path.display().to_string()),
                        message: qi.message.clone(),
                        hint: qi.hint.clone(),
                    });
                }
            }

            let parse_error = if loaded.packs.is_empty() && !loaded.quarantined.is_empty() {
                Some(
                    loaded
                        .quarantined
                        .iter()
                        .flat_map(|q| q.issues.iter().map(|i| format!("[{}] {}", i.code, i.message)))
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            } else {
                None
            };

            let ok = loaded.quarantined.is_empty()
                && issues.iter().all(|i| i.severity != LintSeverity::Error);
            let scenes = build_pack_scene_entries(&loaded.packs);
            let pack_summaries = build_pack_summaries(&loaded.packs);
            let override_targets = build_override_targets(&loaded.packs);

            let pack_id = if loaded.packs.is_empty() {
                "<load-error>".into()
            } else if loaded.packs.len() == 1 {
                loaded.packs[0].pack.id.clone()
            } else {
                loaded
                    .packs
                    .iter()
                    .map(|p| p.pack.id.as_str())
                    .collect::<Vec<_>>()
                    .join(" + ")
            };
            let pack_version = if loaded.packs.is_empty() {
                "0.0.0".into()
            } else if loaded.packs.len() == 1 {
                loaded.packs[0].pack.version.clone()
            } else {
                format!(
                    "{} ({} packs)",
                    loaded.packs[0].pack.version,
                    loaded.packs.len()
                )
            };

            PackStatusResponse {
                mtime_ms: loaded.latest_mtime_ms,
                ok,
                pack_id,
                pack_version,
                ipc_port,
                scenes,
                parse_error,
                issues,
                quarantined_packs: loaded.quarantined,
                overrides_count: loaded.packs.iter().map(|p| p.overrides.len()).sum(),
                distributions_count: loaded.packs.iter().map(|p| p.distributions.len()).sum(),
                anim_layers_count: loaded.packs.iter().map(|p| p.anim_layers.len()).sum(),
                bone_masks_count: loaded.packs.iter().map(|p| p.bone_masks.len()).sum(),
                override_targets,
                packs: pack_summaries,
            }
        }
        Err(err_msg) => {
            let mtime_ms = discover_manifest_paths(pack_path)
                .map(|paths| paths.iter().map(|p| file_mtime_ms(p)).max().unwrap_or(0))
                .unwrap_or(0);
            PackStatusResponse {
                mtime_ms,
                ok: false,
                pack_id: "<load-error>".into(),
                pack_version: "0.0.0".into(),
                ipc_port,
                scenes: Vec::new(),
                parse_error: Some(err_msg.clone()),
                issues: vec![LintIssue {
                    code: "E0225",
                    severity: LintSeverity::Error,
                    field: pack_path.display().to_string(),
                    message: err_msg,
                    hint: None,
                }],
                quarantined_packs: Vec::new(),
                overrides_count: 0,
                distributions_count: 0,
                anim_layers_count: 0,
                bone_masks_count: 0,
                override_targets: Vec::new(),
                packs: Vec::new(),
            }
        }
    }
}

fn metrics_from_height_cm(cm: f32, build: BodyBuild) -> SkeletonMetrics {
    let h_mm = (cm.clamp(80.0, 240.0) * 10.0) as u16;
    let upper_leg = (h_mm as f32 * 0.268) as u16;
    let lower_leg = (h_mm as f32 * 0.262) as u16;
    // Slight 1% natural standing micro-flex keeps feet planted on ground without triggering 0.995 clamp.
    let pelvis = ((upper_leg + lower_leg) as f32 * 0.99) as u16;
    let shoulder = (h_mm as f32 * 0.822) as u16;
    let arm_span = (h_mm as f32 * 1.005) as u16;
    SkeletonMetrics::from_measurements_mm(pelvis, shoulder, arm_span, upper_leg, lower_leg, 25)
        .with_body_build(build)
}

const DEFAULT_POSTURE_CROSSFADE_SEC: f32 = 0.22;

fn quat_from_rot_x(theta_rad: f32) -> [f32; 4] {
    let half = theta_rad * 0.5;
    [half.sin(), 0.0, 0.0, half.cos()]
}

fn quat_from_rot_y(theta_rad: f32) -> [f32; 4] {
    let half = theta_rad * 0.5;
    [0.0, half.sin(), 0.0, half.cos()]
}

fn quat_from_rot_z(theta_rad: f32) -> [f32; 4] {
    let half = theta_rad * 0.5;
    [0.0, 0.0, half.sin(), half.cos()]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    quat_normalize([
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ])
}

fn quat_rotate_vec3(q: [f32; 4], v: [f32; 3]) -> [f32; 3] {
    let [qx, qy, qz, qw] = quat_normalize(q);
    let [vx, vy, vz] = v;
    let tx = 2.0 * (qy * vz - qz * vy);
    let ty = 2.0 * (qz * vx - qx * vz);
    let tz = 2.0 * (qx * vy - qy * vx);
    [
        vx + qw * tx + (qy * tz - qz * ty),
        vy + qw * ty + (qz * tx - qx * tz),
        vz + qw * tz + (qx * ty - qy * tx),
    ]
}

fn quat_from_euler_xyz_deg(deg: [f32; 3]) -> [f32; 4] {
    let qx = quat_from_rot_x(deg[0].to_radians());
    let qy = quat_from_rot_y(deg[1].to_radians());
    let qz = quat_from_rot_z(deg[2].to_radians());
    quat_mul(quat_mul(qx, qy), qz)
}

fn resolve_studio_actor_metrics_and_directional(
    base: SkeletonMetrics,
    directional_override: Option<&BodyMetricsMmSpec>,
) -> (SkeletonMetrics, DirectionalBodyMetricsMm) {
    let mut dir = DirectionalBodyMetricsMm::from_skeleton_metrics(base);
    if let Some(ov) = directional_override {
        dir = dir.with_overrides(ov);
    }
    let eff = dir.apply_to_skeleton_metrics(base, directional_override);
    (eff, dir)
}

fn build_studio_actor_volume(
    pose: &ActorRigPose,
    skel: SkeletonMetrics,
    directional: DirectionalBodyMetricsMm,
    refit_mode: GarmentRefitMode,
) -> ActorBodyVolume {
    let refit_params = refit_mode.default_params().sanitized();
    let mut vol = ActorBodyVolume::from_rig_pose(pose, skel);
    let [pelvis, belly, chest] = build_actor_torso_ellipsoids_with_directional(
        pose.root,
        skel,
        &pose.bones,
        directional,
        refit_params,
        0.0,
        0.0,
    );
    vol.pelvis = pelvis;
    vol.belly = belly;
    vol.chest = chest;

    let rad_scale = refit_params.radial_scale;
    let arm_r = ((directional.arm_radius_mm as f32 / 1000.0) * rad_scale).max(0.020);
    let forearm_r = (arm_r * 0.84).max(0.018);
    let thigh_r = ((directional.thigh_radius_mm as f32 / 1000.0) * rad_scale).max(0.030);
    let calf_r = (thigh_r * 0.78).max(0.024);
    vol.l_upper_arm.radius = arm_r;
    vol.r_upper_arm.radius = arm_r;
    vol.l_forearm.radius = forearm_r;
    vol.r_forearm.radius = forearm_r;
    vol.l_thigh.radius = thigh_r;
    vol.r_thigh.radius = thigh_r;
    vol.l_calf.radius = calf_r;
    vol.r_calf.radius = calf_r;
    vol
}

fn find_pack_socket<'a>(packs: &'a [PackManifest], pack_id: &str, name: &str) -> Option<&'a SocketSpec> {
    let clean = name.strip_prefix("socket:").unwrap_or(name);
    if let Some(pack) = packs.iter().find(|p| p.pack.id == pack_id) {
        if let Some(s) = pack.sockets.get(clean) {
            return Some(s);
        }
        for bp in &pack.body_profiles {
            if let Some(s) = bp.sockets.get(clean) {
                return Some(s);
            }
        }
    }
    for pack in packs {
        if let Some(s) = pack.sockets.get(clean) {
            return Some(s);
        }
        for bp in &pack.body_profiles {
            if let Some(s) = bp.sockets.get(clean) {
                return Some(s);
            }
        }
    }
    None
}

fn build_corridor_overlays_for_frame(
    node: Option<&NodeSpec>,
    packs: &[PackManifest],
    pack_id: &str,
    poses: &[ActorRigPose],
) -> Vec<CorridorOverlayView> {
    let Some(node) = node else {
        return Vec::new();
    };
    let mut views = Vec::new();
    for anchor in node.all_contact_anchors() {
        if anchor.kind != ContactAnchorKind::CorridorAlign {
            continue;
        }
        let candidates = anchor.resolved_target_candidates();
        let target_names: Vec<&str> = if candidates.is_empty() {
            vec!["SKEL_Pelvis"]
        } else {
            candidates
        };
        let Some(owner_pose) = poses
            .iter()
            .find(|p| p.role == anchor.target_role)
            .or_else(|| poses.get(1))
            .or_else(|| poses.first())
        else {
            continue;
        };

        for target_name in target_names {
            let sock_opt = find_pack_socket(packs, pack_id, target_name);
            let parent_bone_name = sock_opt
                .map(|s| s.parent_bone.as_str())
                .unwrap_or_else(|| target_name.strip_prefix("socket:").unwrap_or(target_name));
            let parent_tf = bone_name_to_id(parent_bone_name)
                .and_then(|bid| {
                    owner_pose
                        .bones
                        .iter()
                        .find_map(|&(id, tf)| (id == bid).then_some(tf))
                })
                .unwrap_or(owner_pose.root);

            let local_off = sock_opt.map(|s| s.offset_local).unwrap_or(anchor.offset_local);
            let local_rot = sock_opt
                .map(|s| quat_from_euler_xyz_deg(s.rotation_deg))
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);

            let off_world = quat_rotate_vec3(parent_tf.rotation, local_off);
            let entry_world = [
                parent_tf.position[0] + off_world[0],
                parent_tf.position[1] + off_world[1],
                parent_tf.position[2] + off_world[2],
            ];
            let entry_rot = quat_mul(parent_tf.rotation, local_rot);
            let inward_normal = quat_rotate_vec3(entry_rot, [0.0, 1.0, 0.0]);

            let derived = sock_opt.and_then(|s| s.biomechanics).map(|b| b.to_derived_tuning());
            let entry_radius_m = sock_opt
                .and_then(|s| s.entry_radius_m)
                .unwrap_or(0.035)
                .clamp(0.005, 0.25);
            let min_depth_m = anchor
                .min_depth_m
                .or_else(|| sock_opt.and_then(|s| s.min_depth_m))
                .unwrap_or(0.0)
                .max(0.0);
            let max_depth_m = anchor
                .max_depth_m
                .or_else(|| sock_opt.and_then(|s| s.max_depth_m))
                .unwrap_or(0.18)
                .max(min_depth_m + 0.02);
            let aim_angle_deg = anchor
                .max_cone_deg
                .or_else(|| derived.map(|d| d.aim_angle_deg))
                .unwrap_or(20.0)
                .clamp(2.0, 85.0);
            let hold_aim_angle_deg = sock_opt
                .and_then(|s| s.hold_aim_angle_deg)
                .or_else(|| derived.map(|d| d.hold_aim_angle_deg))
                .unwrap_or((aim_angle_deg + 12.0).min(89.0))
                .max(aim_angle_deg + 1.0);
            let curve_bend_deg = sock_opt.and_then(|s| s.curve_bend_deg).unwrap_or([0.0, 0.0]);
            let raw_waypoints = sock_opt
                .map(|s| s.depth_waypoints.as_slice())
                .unwrap_or(&[]);

            let samples = 12usize;
            let mut spline_points = Vec::with_capacity(samples + 1);
            for i in 0..=samples {
                let u = i as f32 / samples as f32;
                let (p_local, _) =
                    sample_corridor_hermite_spline(raw_waypoints, curve_bend_deg, max_depth_m, u);
                let wp = quat_rotate_vec3(entry_rot, p_local.to_array());
                spline_points.push([
                    entry_world[0] + wp[0],
                    entry_world[1] + wp[1],
                    entry_world[2] + wp[2],
                ]);
            }

            let waypoints = raw_waypoints
                .iter()
                .map(|wp| {
                    let local = [
                        wp.offset_local[0],
                        wp.depth_m.max(0.0) + wp.offset_local[1],
                        wp.offset_local[2],
                    ];
                    let rot_local = quat_rotate_vec3(entry_rot, local);
                    CorridorWaypointView {
                        depth_m: wp.depth_m.max(0.0),
                        position: [
                            entry_world[0] + rot_local[0],
                            entry_world[1] + rot_local[1],
                            entry_world[2] + rot_local[2],
                        ],
                        radius_m: wp.radius_m.unwrap_or(entry_radius_m).clamp(0.005, 0.25),
                    }
                })
                .collect();

            views.push(CorridorOverlayView {
                socket: target_name.to_string(),
                role: anchor.target_role.clone(),
                entry_world,
                rotation: entry_rot,
                inward_normal,
                entry_radius_m,
                min_depth_m,
                max_depth_m,
                aim_angle_deg,
                hold_aim_angle_deg,
                spline_points,
                waypoints,
            });
        }
    }
    views
}

pub fn handle_export_body_profile_api(req: ExportBodyProfileRequest) -> ExportBodyProfileResponse {
    let base_skel = metrics_from_height_cm(req.height_cm, req.build);
    let (eff_skel, directional) =
        resolve_studio_actor_metrics_and_directional(base_skel, req.directional_mm.as_ref());
    let build_slug = format!("{:?}", req.build).to_ascii_lowercase();
    let default_id = format!(
        "studio.{}_{}cm",
        build_slug,
        req.height_cm.clamp(80.0, 240.0).round() as u16
    );
    let body_id = req
        .body_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_id);
    let default_name = format!(
        "Studio {} ({} cm)",
        build_slug,
        req.height_cm.clamp(80.0, 240.0).round() as u16
    );
    let name = req
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&default_name);

    let spec = crate::calibrate_cli::build_body_profile_from_metrics(
        body_id,
        name,
        eff_skel,
        directional,
        req.refit_mode,
    );
    let toml = crate::calibrate_cli::render_body_profile_toml(&spec);
    let lint_issues = crate::calibrate_cli::lint_body_profile_spec(&spec);
    let ok = backlot_stage::parse_body_profile_toml(&toml).is_ok()
        && lint_issues
            .iter()
            .all(|i| i.severity != LintSeverity::Error);
    let filename = format!(
        "{}_body_profile.toml",
        spec.body.id.replace('.', "_")
    );
    ExportBodyProfileResponse {
        ok,
        filename,
        body_id: spec.body.id,
        toml,
        lint_issues,
    }
}

fn quat_normalize(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq.is_finite() && len_sq > 1e-12 {
        let inv = len_sq.sqrt().recip();
        [q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv]
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}

fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let a = quat_normalize(a);
    let mut b = quat_normalize(b);
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        dot = -dot;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    let t = t.clamp(0.0, 1.0);
    if dot > 0.9995 {
        return quat_normalize([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta_0 = dot.clamp(-1.0, 1.0).acos();
    let sin_theta_0 = theta_0.sin();
    let theta = theta_0 * t;
    let s0 = (theta_0 - theta).sin() / sin_theta_0;
    let s1 = theta.sin() / sin_theta_0;
    quat_normalize([
        a[0] * s0 + b[0] * s1,
        a[1] * s0 + b[1] * s1,
        a[2] * s0 + b[2] * s1,
        a[3] * s0 + b[3] * s1,
    ])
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

struct ActorPreviewState {
    target_posture: PostureState,
    from_overrides: Vec<BonePoseOverride>,
    last_overrides: Vec<BonePoseOverride>,
    crossfade_elapsed_sec: f32,
    crossfade_duration_sec: f32,
    blending_posture: bool,
    prev_root_xy: Option<[f32; 2]>,
    stride_phase: f32,
    stride_amp: f32,
}

fn blend_posture_overrides(
    from_overrides: &[BonePoseOverride],
    to_overrides: &[BonePoseOverride],
    skel: SkeletonMetrics,
    alpha: f32,
) -> Vec<BonePoseOverride> {
    let t = alpha.clamp(0.0, 1.0);
    let rest_local = default_biped_local_bones(skel);
    let mut bone_ids: BTreeSet<u16> = BTreeSet::new();
    for ov in from_overrides {
        bone_ids.insert(ov.bone_id);
    }
    for ov in to_overrides {
        bone_ids.insert(ov.bone_id);
    }

    let mut out = Vec::with_capacity(bone_ids.len());
    for bone_id in bone_ids {
        let from_ov = from_overrides.iter().find(|o| o.bone_id == bone_id);
        let to_ov = to_overrides.iter().find(|o| o.bone_id == bone_id);
        let rest_pos = rest_local
            .iter()
            .find(|(id, _)| *id == bone_id)
            .map(|(_, tf)| tf.position)
            .unwrap_or([0.0; 3]);

        let local_translation = if from_ov.and_then(|o| o.local_translation).is_some()
            || to_ov.and_then(|o| o.local_translation).is_some()
        {
            let a = from_ov.and_then(|o| o.local_translation).unwrap_or(rest_pos);
            let b = to_ov.and_then(|o| o.local_translation).unwrap_or(rest_pos);
            Some(lerp3(a, b, t))
        } else {
            None
        };

        let local_rotation = if from_ov.and_then(|o| o.local_rotation).is_some()
            || to_ov.and_then(|o| o.local_rotation).is_some()
        {
            let a = from_ov
                .and_then(|o| o.local_rotation)
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            let b = to_ov
                .and_then(|o| o.local_rotation)
                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
            Some(quat_slerp(a, b, t))
        } else {
            None
        };

        out.push(BonePoseOverride {
            bone_id,
            local_translation,
            local_rotation,
            local_scale: None,
            weight: 1.0,
        });
    }
    out
}

fn build_procedural_walk_layer(stride_phase: f32, stride_amp: f32) -> PoseOverrideLayer {
    let amp = if stride_amp.is_finite() {
        stride_amp.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let phase = if stride_phase.is_finite() {
        stride_phase
    } else {
        0.0
    };
    let s = phase.sin();
    let l_swing = s.max(0.0);
    let r_swing = (-s).max(0.0);

    // Canonical z_up_rh (-Y forward, +X left, +Z up):
    // Negative rot_x swings limb forward (-Y); positive rot_x swings backward (+Y).
    // Positive rot_x on calf flexes knee anatomically backward; negative rot_x on forearm flexes elbow forward.
    let l_thigh = -18.0_f32.to_radians() * s * amp;
    let r_thigh = 18.0_f32.to_radians() * s * amp;
    let l_calf = 28.0_f32.to_radians() * l_swing * amp;
    let r_calf = 28.0_f32.to_radians() * r_swing * amp;
    // Counter-rotate ankles to keep foot capsules horizontal above ground_z = 0.
    let l_foot = -(l_thigh + l_calf);
    let r_foot = -(r_thigh + r_calf);

    let l_upper_arm = 14.0_f32.to_radians() * s * amp;
    let r_upper_arm = -14.0_f32.to_radians() * s * amp;
    let l_forearm = -12.0_f32.to_radians() * amp;
    let r_forearm = -12.0_f32.to_radians() * amp;
    let pelvis_bob_z = 0.015 * s.abs() * amp;

    PoseOverrideLayer {
        additive: true,
        weight: 1.0,
        overrides: vec![
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                local_translation: Some([0.0, 0.0, pelvis_bob_z]),
                local_rotation: None,
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_THIGH,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(l_thigh)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_CALF,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(l_calf)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_FOOT,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(l_foot)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_THIGH,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(r_thigh)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_CALF,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(r_calf)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_FOOT,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(r_foot)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_UPPER_ARM,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(l_upper_arm)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_L_FOREARM,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(l_forearm)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_UPPER_ARM,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(r_upper_arm)),
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_FOREARM,
                local_translation: None,
                local_rotation: Some(quat_from_rot_x(r_forearm)),
                local_scale: None,
                weight: 1.0,
            },
        ],
    }
}

pub fn handle_ik_api(req: IkRequest) -> IkResponse {
    let (a, directional_a) = resolve_studio_actor_metrics_and_directional(
        metrics_from_height_cm(req.actor_a_cm, req.actor_a_build),
        req.actor_a_directional_mm.as_ref(),
    );
    let (b, directional_b) = resolve_studio_actor_metrics_and_directional(
        metrics_from_height_cm(req.actor_b_cm, req.actor_b_build),
        req.actor_b_directional_mm.as_ref(),
    );
    let report = solve_pair_alignment_probe(
        a,
        b,
        req.separation_m,
        0.0,
        req.allow_pelvis_compensation,
        req.max_knee_flex_deg,
        [0.0, 0.0, 0.0],
    );

    let init_handle = EntityHandle::new(1, 1);
    let targ_handle = EntityHandle::new(2, 1);
    let init_root = TransformPod {
        position: [0.0, 0.0, 0.0],
        rotation: quat_from_rot_z(std::f32::consts::PI),
    };
    let targ_root = TransformPod {
        position: [0.0, report.effective_separation_m, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };

    let pose_b = evaluate_actor_rig_pose_with_layers(
        "target",
        targ_handle,
        targ_root,
        b,
        PostureState::Standing,
        &[],
        [0.0; 3],
        &[],
    );
    let vol_b = build_studio_actor_volume(&pose_b, b, directional_b, req.actor_b_refit_mode);

    let b_sh_z = (b.shoulder_height_mm as u32 + b.heel_offset_mm as u32) as f32 / 1000.0;
    let cleared = compute_region_surface_clearance_with_context_m(
        b,
        Some("SKEL_Spine3"),
        [0.0, 0.0, 0.0].into(),
        Some(a),
        Some(LimbSlot::RightHand),
        Some([0.0, -1.0, 0.0].into()),
    );
    let pin_target = [
        cleared.x,
        report.effective_separation_m + cleared.y,
        b_sh_z + cleared.z,
    ];
    let a_sh_z = (a.shoulder_height_mm as u32 + a.heel_offset_mm as u32) as f32 / 1000.0;
    let pin_pole = [0.22, -0.15, (a_sh_z - 0.35).max(0.4)];
    let pelvis_off = [0.0, 0.0, -report.pelvis_drop_mm / 1000.0];
    let pose_a = evaluate_actor_rig_pose_with_layers(
        "initiator",
        init_handle,
        init_root,
        a,
        PostureState::Standing,
        &[],
        pelvis_off,
        &[(LimbSlot::RightHand, pin_target, pin_pole, 1.0)],
    );
    let vol_a = build_studio_actor_volume(&pose_a, a, directional_a, req.actor_a_refit_mode);
    let allow = [ExpectedContact {
        role_a: "initiator".into(),
        part_a: "r_hand".into(),
        role_b: "target".into(),
        part_b: "chest".into(),
        max_squish_mm: 45.0,
        allow_overlap: false,
        reason: "ik_pin".into(),
    }];
    let penetrations = check_actor_pair_penetrations(&vol_a, &vol_b, &allow);

    IkResponse {
        report,
        hash_a: format!("{:08x}", a.hash & 0xFFFF_FFFF),
        hash_b: format!("{:08x}", b.hash & 0xFFFF_FFFF),
        poses: vec![pose_a, pose_b],
        volumes: vec![vol_a, vol_b],
        penetrations,
        directional_a,
        directional_b,
    }
}

fn compute_dynamic_sim_ticks(
    scene: &SceneSpec,
    start_node: Option<&str>,
    separation_m: f32,
    capture_radius_m: f32,
    intensity: f32,
) -> u64 {
    let entry_id = start_node
        .filter(|s| !s.is_empty())
        .unwrap_or(scene.entry_node.as_str());
    let mut visited = BTreeSet::new();
    let mut queue = VecDeque::new();
    queue.push_back(entry_id);
    let mut scene_sec = 0.0f32;

    while let Some(nid) = queue.pop_front() {
        if !visited.insert(nid) {
            continue;
        }
        let Some(node) = scene.nodes.iter().find(|n| n.id == nid) else {
            continue;
        };
        let dur = if node.duration_sec.is_finite() {
            node.duration_sec.max(0.1)
        } else {
            1.0
        };
        if node.looping {
            scene_sec += dur.clamp(0.5, 2.5);
        } else {
            scene_sec += dur;
        }
        for edge in &scene.edges {
            if edge.from == nid {
                queue.push_back(edge.to.as_str());
            }
        }
    }

    let rate_scale = 0.70 + 0.80 * intensity.clamp(0.0, 1.0);
    let scaled_scene_sec = scene_sec.max(0.5) / rate_scale;
    let move_speed = scene.approach.move_speed.speed_mps().max(0.5);
    let approach_sec = ((separation_m - capture_radius_m).max(0.0) / move_speed) + 0.5;
    let total_sec = scaled_scene_sec + approach_sec + 0.25;
    let ticks = (total_sec * 60.0).ceil() as u64;
    ticks.clamp(135, 600)
}

fn select_anchor_kind(scene: &SceneSpec, requested: Option<&str>) -> Option<String> {
    if let Some(req_k) = requested.filter(|s| !s.trim().is_empty()) {
        return Some(req_k.trim().to_string());
    }
    scene
        .allowed_anchors
        .iter()
        .find(|a| a.as_str() != "open_ground")
        .cloned()
        .or_else(|| scene.allowed_anchors.first().cloned())
}

fn spawn_proxy_anchor(
    bridge: &mut MockBridge,
    kind: Option<&str>,
    sep_m: f32,
) -> Option<AnchorView> {
    let kind_str = kind?;
    if kind_str == "open_ground" {
        return None;
    }

    let (center, half_extents) = match kind_str {
        "wall" => ([0.0, sep_m + 0.26, 1.15], [1.20, 0.12, 1.15]),
        "seat" | "chair" | "bench" | "couch" | "sofa" => {
            ([0.0, sep_m + 0.06, 0.23], [0.36, 0.30, 0.23])
        }
        "bed" | "mattress" => ([0.0, sep_m + 0.42, 0.27], [0.95, 1.05, 0.27]),
        "vehicle_hood" => ([0.0, sep_m + 0.58, 0.48], [0.90, 0.60, 0.48]),
        "vehicle_side" => ([0.56, sep_m + 0.10, 0.72], [0.14, 1.10, 0.72]),
        "vehicle_interior" | "vehicle" => ([0.0, sep_m + 0.10, 0.45], [0.75, 0.95, 0.45]),
        _ => ([0.0, sep_m + 0.32, 0.45], [0.55, 0.35, 0.45]),
    };

    let anchor_id = 1u64;
    let rotation = [0.0, 0.0, 0.0, 1.0];
    bridge.add_anchor(AnchorSnapshot {
        anchor_id,
        anchor_type: hash_canonical_str(kind_str),
        transform: TransformPod {
            position: center,
            rotation,
        },
        bounds_half_extents: half_extents,
        host_entity: None,
        parent_entity: None,
        parent_bone_hash: 0,
        reserved_by: None,
    });

    Some(AnchorView {
        anchor_id,
        kind: kind_str.to_string(),
        center,
        rotation,
        half_extents,
    })
}

fn ik_limb_to_slot(limb: IkLimb) -> LimbSlot {
    match limb {
        IkLimb::LeftHand => LimbSlot::LeftHand,
        IkLimb::RightHand => LimbSlot::RightHand,
        IkLimb::LeftFoot => LimbSlot::LeftFoot,
        IkLimb::RightFoot => LimbSlot::RightFoot,
    }
}

type ActiveIkPinTuple = (LimbSlot, [f32; 3], [f32; 3], f32);
type ActiveActorIkMap = BTreeMap<EntityHandle, BTreeMap<u32, ActiveIkPinTuple>>;

#[allow(clippy::too_many_arguments)]
fn build_studio_expected_contacts(
    node: Option<&NodeSpec>,
    snapshot: &ManifestSnapshot,
    pack_id: &str,
    active_windows: &[backlot_stage::ActiveWindow],
    profile: AuditSceneProfile,
    roles_order: &[String],
    active_pins: &ActiveActorIkMap,
    role_handles: &BTreeMap<String, EntityHandle>,
) -> Vec<ExpectedContact> {
    let mut out = Vec::new();
    let max_squish_mm = 45.0;
    let mut push = |ra: &str, pa: &str, rb: &str, pb: &str, reason: &str| {
        out.push(ExpectedContact {
            role_a: ra.to_string(),
            part_a: pa.to_string(),
            role_b: rb.to_string(),
            part_b: pb.to_string(),
            max_squish_mm,
            allow_overlap: false,
            reason: reason.to_string(),
        });
    };

    if let Some(n) = node {
        for pin in &n.ik_pins {
            if pin.target_kind != IkTargetKind::RoleBone {
                continue;
            }
            let Some(dst_role) = pin.target_role.as_deref() else {
                continue;
            };
            let slot = ik_limb_to_slot(pin.limb);
            let is_active = role_handles
                .get(&pin.source_role)
                .and_then(|h| active_pins.get(h))
                .and_then(|m| m.get(&(slot as u32)))
                .is_some_and(|&(_, _, _, w)| w > 0.1);
            if !is_active {
                continue;
            }
            let (end_part, mid_part) = limb_part_names(slot);
            for &dst_part in target_bone_or_socket_to_proxy_parts(
                pin.target_bone.as_deref(),
                pack_id,
                Some(snapshot),
            ) {
                push(&pin.source_role, end_part, dst_role, dst_part, "ik_pin");
                if matches!(profile, AuditSceneProfile::Grapple | AuditSceneProfile::Hug) {
                    push(
                        &pin.source_role,
                        mid_part,
                        dst_role,
                        dst_part,
                        "ik_pin_wrap",
                    );
                }
            }
        }

        for anchor in n.all_contact_anchors() {
            match anchor.kind {
                ContactAnchorKind::ChestToChest => {
                    push(
                        &anchor.source_role,
                        "chest",
                        &anchor.target_role,
                        "chest",
                        "contact_anchor_chest",
                    );
                }
                ContactAnchorKind::PelvisToPelvis => {
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "pelvis",
                        "contact_anchor_pelvis",
                    );
                }
                ContactAnchorKind::PelvisToThigh => {
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "l_thigh",
                        "contact_anchor_pelvis_thigh",
                    );
                    push(
                        &anchor.source_role,
                        "pelvis",
                        &anchor.target_role,
                        "r_thigh",
                        "contact_anchor_pelvis_thigh",
                    );
                }
                ContactAnchorKind::BoneToBone | ContactAnchorKind::CorridorAlign => {
                    let src_parts = target_bone_or_socket_to_proxy_parts(
                        anchor.source_bone.as_deref(),
                        pack_id,
                        Some(snapshot),
                    );
                    let candidates = anchor.resolved_target_candidates();
                    let target_refs: Vec<Option<&str>> = if candidates.is_empty() {
                        vec![anchor.target_bone.as_deref()]
                    } else {
                        candidates.into_iter().map(Some).collect()
                    };
                    for target_ref in target_refs {
                        let dst_parts = target_bone_or_socket_to_proxy_parts(
                            target_ref,
                            pack_id,
                            Some(snapshot),
                        );
                        for &sp in src_parts {
                            for &dp in dst_parts {
                                push(
                                    &anchor.source_role,
                                    sp,
                                    &anchor.target_role,
                                    dp,
                                    "contact_anchor_bone_to_bone",
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    if roles_order.len() >= 2 {
        let r0 = &roles_order[0];
        let r1 = &roles_order[1];
        for win in active_windows {
            if win.kind == ActionWindowKind::Hit {
                let target_role = if &win.role == r0 { r1 } else { r0 };
                for limb in ["l_hand", "r_hand", "l_forearm", "r_forearm", "l_foot", "r_foot"] {
                    for target_part in ["head", "chest", "belly", "l_upper_arm", "r_upper_arm"] {
                        push(&win.role, limb, target_role, target_part, "hit_window");
                    }
                }
            }
        }
    }

    if let Some(n) = node {
        let rules = resolve_node_contact_rules(n, &snapshot.contact_profiles, Some(pack_id));
        if !rules.is_empty() {
            for i in 0..roles_order.len() {
                for j in (i + 1)..roles_order.len() {
                    apply_contact_rules_to_expected(
                        &rules,
                        &roles_order[i],
                        &roles_order[j],
                        &mut out,
                    );
                }
            }
        }
    }
    out
}

fn update_procedural_state_from_commands(
    cmds: &[SceneCommand],
    active_pelvis: &mut BTreeMap<EntityHandle, [f32; 3]>,
    active_ik: &mut ActiveActorIkMap,
    active_layers: &mut BTreeMap<EntityHandle, BTreeMap<u64, PoseOverrideLayer>>,
    outfit_swapped: &mut bool,
    keyframes_out: &mut Vec<String>,
) {
    for cmd in cmds {
        match cmd {
            SceneCommand::SwapVariation {
                slot,
                drawable,
                texture,
                ..
            } => {
                *outfit_swapped = true;
                keyframes_out.push(format!("VariationSwap(slot={slot},d={drawable},t={texture})"));
            }
            SceneCommand::RestoreActorAppearance { actor, .. } => {
                *outfit_swapped = false;
                active_pelvis.remove(actor);
                active_ik.remove(actor);
                active_layers.remove(actor);
            }
            SceneCommand::TriggerAudioCue { volume, .. } => {
                keyframes_out.push(format!("AudioCue(vol={volume:.2})"));
            }
            SceneCommand::SetEuphoriaStiffness { stiffness, .. } => {
                if *stiffness > 0.0 {
                    keyframes_out.push(format!("Euphoria(stiff={stiffness:.2})"));
                }
            }
            SceneCommand::AttachProp { bone_id, .. } => {
                let bname = bone_id_to_name(*bone_id).unwrap_or("prop");
                keyframes_out.push(format!("PropAttach({bname})"));
            }
            SceneCommand::DetachProp { .. } => {
                keyframes_out.push("PropDetach".to_string());
            }
            SceneCommand::SetPelvisOffset {
                actor,
                delta_world,
                weight,
            } => {
                if *weight > 1e-4 && weight.is_finite() {
                    let w = weight.clamp(0.0, 1.0);
                    active_pelvis.insert(
                        *actor,
                        [
                            delta_world[0] * w,
                            delta_world[1] * w,
                            delta_world[2] * w,
                        ],
                    );
                } else {
                    active_pelvis.remove(actor);
                }
            }
            SceneCommand::SetTwoBoneIkPin {
                actor,
                limb,
                target_world,
                pole_world,
                weight,
            } => {
                let entry = active_ik.entry(*actor).or_default();
                if *weight > 1e-4 && weight.is_finite() {
                    entry.insert(*limb as u32, (*limb, *target_world, *pole_world, *weight));
                } else {
                    entry.remove(&(*limb as u32));
                }
            }
            SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                additive,
                weight,
                overrides,
                ..
            } => {
                // Studio preview evaluates `active_pelvis` + `active_ik` directly on top of
                // base `.bclip` or smoothly crossfaded procedural postures; do not treat the
                // Stage-1 pre-expression IK layer as a base `.bclip` or double-solve pins.
                if backlot_bridge::is_pre_expr_ik_clip_hash(*clip_hash) {
                    continue;
                }
                let entry = active_layers.entry(*actor).or_default();
                if *weight > 1e-4 && weight.is_finite() && !overrides.is_empty() {
                    entry.insert(
                        *clip_hash,
                        PoseOverrideLayer {
                            additive: *additive,
                            weight: *weight,
                            overrides: overrides.clone(),
                        },
                    );
                } else {
                    entry.remove(clip_hash);
                }
            }
            _ => {}
        }
    }
}

fn parse_wearables_list(names: &[String]) -> WearableFlags {
    let mut flags = WearableFlags::empty();
    for name in names {
        if let Some(w) = WearableFlags::from_canonical_name(name) {
            flags.insert(w);
        }
    }
    flags
}

fn build_layer_trace_view(
    role: &str,
    trace: &backlot_stage::ActorLayerEvalTrace,
    tags: Option<&backlot_stage::EffectiveEntityTags>,
) -> SimActorLayerTraceView {
    SimActorLayerTraceView {
        role: role.to_string(),
        yielded_to_scene: trace.yielded_to_scene,
        effective_tags: tags
            .map(|t| {
                t.tags
                    .iter()
                    .map(|p| format!("{} ({}:{})", p.tag, p.pack_id, p.rule_id))
                    .collect()
            })
            .unwrap_or_default(),
        active_layers: trace
            .active_layers
            .iter()
            .map(|(slot, (pid, lid))| format!("{slot:?}: {pid}:{lid}"))
            .collect(),
        candidates: trace
            .candidates
            .iter()
            .map(|c| SimLayerCandidateView {
                pack_id: c.pack_id.clone(),
                layer_id: c.layer_id.clone(),
                slot: format!("{:?}", c.slot),
                priority: c.priority,
                matched: c.matched,
                selected: c.selected,
                detail: format!("{}: {}", c.condition_trace.op, c.condition_trace.detail),
            })
            .collect(),
    }
}

pub fn handle_sim_api(pack_path: &Path, req: SimRequest) -> Result<SimResponse, String> {
    let loaded = load_studio_packs_with_dirs(pack_path)?;
    let (chosen_pack, chosen_scene) = resolve_scene_in_packs(&loaded.packs, &req.scene_id)?;
    let chosen_pack_id = chosen_pack.pack.id.as_str();
    let scene_id = chosen_scene.id.clone();

    if let Some(start_node) = req.start_node.as_deref().filter(|s| !s.is_empty()) {
        if !chosen_scene.nodes.iter().any(|n| n.id == start_node) {
            return Err(format!(
                "unknown start_node `{start_node}` in scene `{scene_id}`"
            ));
        }
    }

    let clip_lib = load_bclip_library_for_packs(&loaded.packs, &loaded.pack_base_dirs);
    let witness_tag = chosen_scene
        .visibility_tags
        .first()
        .map(String::as_str)
        .unwrap_or("public_disturbance");

    let (skel_a, directional_a) = resolve_studio_actor_metrics_and_directional(
        metrics_from_height_cm(req.actor_a_cm, req.actor_a_build),
        req.actor_a_directional_mm.as_ref(),
    );
    let (skel_b, directional_b) = resolve_studio_actor_metrics_and_directional(
        metrics_from_height_cm(req.actor_b_cm, req.actor_b_build),
        req.actor_b_directional_mm.as_ref(),
    );
    let capture_radius_m = compute_pair_capture_radius_m(chosen_scene, skel_a, skel_b);
    let capture_radius_auto = chosen_scene.approach.capture_radius_m.is_none();

    let sep_m = if req.separation_m.is_finite() {
        req.separation_m.clamp(0.25, 4.0)
    } else {
        0.55
    };

    let mut bridge = MockBridge::default();
    let role_count = chosen_scene.roles.len();
    let init_base_yaw = if role_count > 1 {
        std::f32::consts::PI
    } else {
        0.0
    };
    let nudge_yaw_rad = if req.nudge_yaw_deg.is_finite() {
        req.nudge_yaw_deg
            .to_radians()
            .clamp(-std::f32::consts::PI, std::f32::consts::PI)
    } else {
        0.0
    };

    let mut role_order: Vec<String> = Vec::new();
    let mut role_handles: BTreeMap<String, EntityHandle> = BTreeMap::new();
    let mut role_skels: BTreeMap<EntityHandle, SkeletonMetrics> = BTreeMap::new();

    let initiator = bridge.spawn_actor(
        421,
        TransformPod {
            position: [0.0, 0.0, 0.0],
            rotation: quat_from_rot_z(init_base_yaw),
        },
        skel_a,
        true,
    );
    let first_slot = chosen_scene
        .roles
        .first()
        .map_or_else(|| "initiator".to_string(), |r| r.slot.clone());
    role_order.push(first_slot.clone());
    role_handles.insert(first_slot.clone(), initiator);
    role_skels.insert(initiator, skel_a);

    let target = bridge.spawn_actor(
        422,
        TransformPod {
            position: [0.0, sep_m, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        skel_b,
        false,
    );
    if role_count >= 2 {
        let second_slot = chosen_scene.roles[1].slot.clone();
        role_order.push(second_slot.clone());
        role_handles.insert(second_slot, target);
        role_skels.insert(target, skel_b);
    }

    for (idx, role_spec) in chosen_scene.roles.iter().enumerate().skip(2) {
        let side = if idx % 2 == 0 { 0.85 } else { -0.85 };
        let extra_skel = SkeletonMetrics::preset_average();
        let extra = bridge.spawn_actor(
            424 + idx as u64,
            TransformPod {
                position: [side, sep_m * 0.5, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            extra_skel,
            false,
        );
        role_order.push(role_spec.slot.clone());
        role_handles.insert(role_spec.slot.clone(), extra);
        role_skels.insert(extra, extra_skel);
    }

    let witness = bridge.spawn_actor(
        423,
        TransformPod {
            position: [5.0, 5.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        },
        SkeletonMetrics::preset_average(),
        false,
    );

    if !req.actor_a_wearables.is_empty() {
        bridge.set_actor_wearables(initiator, parse_wearables_list(&req.actor_a_wearables));
    }
    if !req.actor_b_wearables.is_empty() {
        bridge.set_actor_wearables(target, parse_wearables_list(&req.actor_b_wearables));
    }
    if let Some(w) = req.weather.as_deref().filter(|s| !s.trim().is_empty()) {
        bridge.set_weather_hash(hash_canonical_str(w.trim()));
    }
    if let Some(wl) = req.wanted_level {
        bridge.set_wanted_level(wl);
    }

    let resolved_anchor_kind = select_anchor_kind(chosen_scene, req.anchor_kind.as_deref());
    let anchor_view = spawn_proxy_anchor(&mut bridge, resolved_anchor_kind.as_deref(), sep_m);
    let anchor_id = anchor_view.as_ref().map(|a| a.anchor_id);

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&loaded.packs, &mut init_cmds);
    let studio_snapshot = manager.current();
    let mut runner = SceneRunner::default();
    let mut layer_runner = ConditionalLayerRunner::new();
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
    for tag in &req.actor_a_tags {
        if !tag.trim().is_empty() {
            sim.add_status_tag(421, tag.trim(), None);
        }
    }
    for tag in &req.actor_b_tags {
        if !tag.trim().is_empty() {
            sim.add_status_tag(422, tag.trim(), None);
        }
    }

    let scene_full_id = format!("{chosen_pack_id}:{scene_id}");
    let scene_hash = hash_canonical_str(&scene_full_id);
    let scene_profile = resolve_scene_profile(chosen_scene, AuditSceneProfile::Auto);

    let mut nudges = AlignmentNudgeStore::default();
    let nudge = AlignmentNudge {
        dx_m: req.nudge_dx_mm / 1000.0,
        dy_m: req.nudge_dy_mm / 1000.0,
        dz_m: req.nudge_dz_mm / 1000.0,
        yaw_rad: nudge_yaw_rad,
    };
    nudges.set(
        NudgeKey {
            scene_hash,
            skel_a: skel_a.hash,
            skel_b: skel_b.hash,
        },
        nudge,
    );
    let applied_nudge = nudges.get(NudgeKey {
        scene_hash,
        skel_a: skel_a.hash,
        skel_b: skel_b.hash,
    });

    let total_ticks = compute_dynamic_sim_ticks(
        chosen_scene,
        req.start_node.as_deref(),
        sep_m,
        capture_radius_m,
        req.intensity,
    );

    let mut active_scene_id = None;
    let mut snap = WorldSnapshot::with_capacity(8, 128, 4, 4);
    let mut frames = Vec::with_capacity(total_ticks as usize);
    let mut current_gen = 1u64;
    let mut witness_seen = false;
    let mut combat_aborted = false;
    let mut outfit_swapped = false;
    let mut arrived_sep: Option<f32> = None;
    let mut intensity_applied = false;
    let mut start_node_applied = false;
    let mut triggered_nodes_for_action: BTreeSet<String> = BTreeSet::new();

    let mut active_pelvis: BTreeMap<EntityHandle, [f32; 3]> = BTreeMap::new();
    let mut active_ik: ActiveActorIkMap = BTreeMap::new();
    let mut active_layers: BTreeMap<EntityHandle, BTreeMap<u64, PoseOverrideLayer>> =
        BTreeMap::new();

    let mut active_overrides: Vec<SimOverrideHit> = Vec::new();
    let mut seen_override_keys: BTreeSet<(String, String)> = BTreeSet::new();
    let mut captured_layer_traces: BTreeMap<String, SimActorLayerTraceView> = BTreeMap::new();
    let mut preview_states: BTreeMap<EntityHandle, ActorPreviewState> = BTreeMap::new();
    let mut prev_playing_node: Option<String> = None;
    let mut prev_is_approaching = false;
    let mut prev_sim_time_sec: Option<f64> = None;
    let mut foot_lock_cache = FootLockCache::default();
    let mut live_foot_l = LiveFootChannel::default();
    let mut live_foot_r = LiveFootChannel::default();

    for tick in 1..=total_ticks {
        bridge.capture_snapshot(tick, &mut snap);
        let dt_sec = prev_sim_time_sec
            .map(|prev| (snap.sim_time_sec - prev).clamp(1.0 / 240.0, 0.25) as f32)
            .unwrap_or(1.0 / 60.0);
        prev_sim_time_sec = Some(snap.sim_time_sec);

        if let Some(stam_a) = req.actor_a_stamina {
            if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == initiator) {
                a.stamina_norm = stam_a.clamp(0.0, 1.0);
            }
        }
        if let Some(stam_b) = req.actor_b_stamina {
            if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == target) {
                a.stamina_norm = stam_b.clamp(0.0, 1.0);
            }
        }

        if req.witness_alert && tick == 60 {
            snap.witnesses.push(WitnessEvent {
                witness,
                subject: initiator,
                distance_m: 11.0,
                line_of_sight: true,
            });
            witness_seen = true;
        }
        if req.combat_interrupt && tick >= 120 {
            if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == target) {
                a.flags.insert(ActorStateFlags::IN_COMBAT);
            }
        }

        // Apply live yaw nudge on Stage 2 root transform before SceneRunner & pose eval.
        if active_scene_id.is_some() && nudge_yaw_rad.abs() > 1e-4 {
            let is_approaching = active_scene_id
                .and_then(|sid| runner.scene_phase(sid))
                .is_some_and(|p| matches!(p, ScenePhase::Approaching { .. }));
            if !is_approaching {
                if let Some(a) = snap.actors.iter_mut().find(|a| a.handle == initiator) {
                    a.root.rotation = quat_from_rot_z(init_base_yaw + nudge_yaw_rad);
                }
            }
        }

        let mut tick_cmds = Vec::new();
        if tick == 1 {
            tick_cmds.append(&mut init_cmds);
        }

        if tick == 1 || tick.is_multiple_of(60) {
            let active_actors = if active_scene_id.is_some() {
                role_order
                    .iter()
                    .filter_map(|r| role_handles.get(r).copied())
                    .collect()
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
            runner.admission = backlot_stage::admission::Admission::offline_humans(&snap);
            active_scene_id = runner.start_scene(
                &mut manager,
                scene_hash,
                role_handles.clone(),
                anchor_id,
                &mut tick_cmds,
            );
            if let Some(sid) = active_scene_id {
                if let Some(name) = req.phase_warp.as_deref().filter(|s| !s.is_empty()) {
                    let profile = PhaseWarpProfile::from_name(name)
                        .ok_or_else(|| format!("unknown phase_warp profile '{name}'"))?;
                    runner.set_scene_phase_warp(sid, profile)?;
                }
                if let Some(scale) = req.spring_bone_scale {
                    runner.set_spring_bone_scale(sid, scale)?;
                }
            }
        }

        if req.hot_reload && tick == 45 {
            current_gen = manager.swap_packs(&loaded.packs, &mut tick_cmds);
        }

        if let Some(sid) = active_scene_id {
            for (in_tick, role, action) in &req.trigger_inputs {
                if *in_tick == tick {
                    runner.submit_input(sid, role.as_str(), action.as_str());
                }
            }
        }

        runner.tick_with_clips(
            &snap,
            &mut manager,
            &sim,
            Some(&nudges),
            Some(&clip_lib),
            &mut tick_cmds,
        );

        // Apply start_node jump immediately upon entering Playing, and set intensity.
        if let Some(sid) = active_scene_id {
            if runner.scene_phase(sid).is_none() {
                active_scene_id = None;
                outfit_swapped = false;
            } else if matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                if !start_node_applied {
                    start_node_applied = true;
                    if let Some(target_node) = req.start_node.as_deref().filter(|s| !s.is_empty())
                    {
                        if runner.current_node_id(sid) != Some(target_node) {
                            let mut jump_cmds = Vec::new();
                            if runner.jump_to_node(
                                sid,
                                target_node,
                                &snap,
                                &sim,
                                Some(&nudges),
                                Some(&clip_lib),
                                &mut jump_cmds,
                            ) {
                                tick_cmds.append(&mut jump_cmds);
                            }
                        }
                    }
                }
                if !intensity_applied {
                    runner.set_scene_intensity(sid, req.intensity, &mut tick_cmds);
                    intensity_applied = true;
                }
            }
        }

        // Evaluate conditional anim_layers & distributions on non-scene actors (and pre-entry).
        layer_runner.tick(
            &snap,
            &manager.current(),
            &sim,
            &runner,
            Some(&clip_lib),
            &mut tick_cmds,
        );
        for (role_name, &handle) in &role_handles {
            if let Some(trace) = layer_runner.trace_for_actor(handle) {
                let tags = layer_runner.tags_for_actor(handle);
                let should_record = !trace.yielded_to_scene
                    || !captured_layer_traces.contains_key(role_name);
                if should_record {
                    captured_layer_traces.insert(
                        role_name.clone(),
                        build_layer_trace_view(role_name, trace, tags),
                    );
                }
            }
        }

        if tick == total_ticks.saturating_sub(2) {
            if let Some(sid) = active_scene_id.take() {
                runner.abort_scene(&mut manager, sid, &mut tick_cmds);
                outfit_swapped = false;
            }
            current_gen = manager.swap_packs(&[], &mut tick_cmds);
        }

        let mut active_keyframes = Vec::new();
        update_procedural_state_from_commands(
            &tick_cmds,
            &mut active_pelvis,
            &mut active_ik,
            &mut active_layers,
            &mut outfit_swapped,
            &mut active_keyframes,
        );

        let cmd_strings: Vec<String> = tick_cmds.iter().map(|c| format!("{c:?}")).collect();
        let stamped: Vec<StampedCommand> = tick_cmds
            .into_iter()
            .map(|command| StampedCommand {
                issued_tick: tick,
                command,
            })
            .collect();
        bridge.execute_commands(tick, &stamped);
        if chosen_scene.tags.iter().any(|tag| tag == "shared_origin") {
            backlot_stage::pose_eval::refresh_mock_pose_roots(&bridge, &mut snap);
        }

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
            .unwrap_or(sep_m);
        let live_sep = (targ_y - init_y).max(0.24);

        let is_approaching = active_scene_id
            .and_then(|sid| runner.scene_phase(sid))
            .is_some_and(|p| matches!(p, ScenePhase::Approaching { .. }));
        let is_playing = active_scene_id
            .and_then(|sid| runner.scene_phase(sid))
            .is_some_and(|p| matches!(p, ScenePhase::Playing));

        if active_scene_id.is_some() && !is_approaching {
            arrived_sep.get_or_insert(live_sep);
        }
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
        let current_spec_node = if is_playing {
            chosen_scene.nodes.iter().find(|n| n.id == active_node)
        } else {
            None
        };

        let runner_windows: Vec<backlot_stage::ActiveWindow> = active_scene_id
            .map(|sid| runner.active_windows(sid).to_vec())
            .unwrap_or_default();

        // Auto-submit `req.trigger_action` when matching window or OnInput edge opens.
        if let (Some(sid), Some(action)) = (
            active_scene_id.filter(|_| is_playing),
            req.trigger_action.as_deref().filter(|s| !s.is_empty()),
        ) {
            if !triggered_nodes_for_action.contains(&active_node) {
                if let Some(win) = runner_windows.iter().find(|w| {
                    w.input_action.as_deref() == Some(action)
                        || (w.input_action.is_none()
                            && matches!(
                                w.kind,
                                ActionWindowKind::Parry | ActionWindowKind::BranchInput
                            ))
                }) {
                    runner.submit_input(sid, win.role.clone(), action.to_string());
                    triggered_nodes_for_action.insert(active_node.clone());
                } else if chosen_scene.edges.iter().any(|e| {
                    e.from == active_node
                        && e.trigger == backlot_stage::manifest::EdgeTrigger::OnInput
                        && e.input_action.as_deref().is_none_or(|exp| exp == action)
                }) {
                    runner.submit_input(sid, first_slot.clone(), action.to_string());
                    triggered_nodes_for_action.insert(active_node.clone());
                }
            }
        }

        // Check active partial override for current Playing node.
        let active_override = if is_playing {
            let mgr_snap = manager.current();
            resolve_active_override(&mgr_snap, scene_hash, &active_node, &role_handles, &sim).map(
                |ov| {
                    if seen_override_keys.insert((active_node.clone(), ov.id.clone())) {
                        active_overrides.push(SimOverrideHit {
                            tick,
                            node_id: active_node.clone(),
                            override_id: ov.id.clone(),
                            priority: ov.priority,
                            facial_expression: ov.facial_expression.clone(),
                            camera_hint: ov.camera_hint.clone(),
                        });
                    }
                    ov.id.clone()
                },
            )
        } else {
            None
        };

        let posture = current_spec_node
            .map(|n| {
                if !n.postures.is_empty() {
                    n.postures
                        .iter()
                        .map(|(r, p)| format!("{r}:{}", format!("{:?}", p.posture).to_lowercase()))
                        .collect::<Vec<_>>()
                        .join(" / ")
                } else {
                    match (n.posture_in, n.posture_out) {
                        (Some(a), Some(b)) if a != b => format!("{a:?} -> {b:?}").to_lowercase(),
                        (Some(a), _) => format!("{a:?}").to_lowercase(),
                        _ => "standing".to_string(),
                    }
                }
            })
            .unwrap_or_else(|| {
                if active_node.starts_with("stage1") {
                    "locomotion".to_string()
                } else {
                    "standing".to_string()
                }
            });

        let incoming_edge_crossfade = prev_playing_node
            .as_deref()
            .filter(|prev| is_playing && *prev != active_node.as_str())
            .and_then(|prev| {
                chosen_scene
                    .edges
                    .iter()
                    .find(|e| e.from == prev && e.to == active_node)
                    .map(|e| e.crossfade_sec)
            })
            .filter(|cf| cf.is_finite() && *cf > 0.02);

        // Evaluate REAL 22-bone 3D poses + 14-volume proxies + penetrations for all actors!
        let mut poses = Vec::with_capacity(role_order.len());
        let mut volumes = Vec::with_capacity(role_order.len());
        for role_name in &role_order {
            let Some(&actor_h) = role_handles.get(role_name) else {
                continue;
            };
            let Some(actor_snap) = snap.actors.iter().find(|a| a.handle == actor_h) else {
                continue;
            };
            let skel = *role_skels.get(&actor_h).unwrap_or(&actor_snap.skeleton);
            let actor_posture = if let Some(n) = current_spec_node {
                if let Some(rp) = n.role_posture_spec(role_name) {
                    rp.posture
                } else {
                    let p_in = n.posture_in.unwrap_or(PostureState::Standing);
                    let p_out = n.posture_out.unwrap_or(p_in);
                    if node_t >= n.duration_sec * 0.5 {
                        p_out
                    } else {
                        p_in
                    }
                }
            } else {
                PostureState::Standing
            };
            let layers: Vec<PoseOverrideLayer> = active_layers
                .get(&actor_h)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            let has_active_bclip = layers
                .iter()
                .any(|l| !l.additive && l.weight > 1e-4 && !l.overrides.is_empty());
            let pelvis_off = active_pelvis.get(&actor_h).copied().unwrap_or([0.0; 3]);
            let pins: Vec<(LimbSlot, [f32; 3], [f32; 3], f32)> = active_ik
                .get(&actor_h)
                .map(|m| m.values().copied().collect())
                .unwrap_or_default();

            let preview = preview_states
                .entry(actor_h)
                .or_insert_with(|| ActorPreviewState {
                    target_posture: actor_posture,
                    from_overrides: Vec::new(),
                    last_overrides: posture_base_pose_overrides(skel, actor_posture),
                    crossfade_elapsed_sec: 0.0,
                    crossfade_duration_sec: DEFAULT_POSTURE_CROSSFADE_SEC,
                    blending_posture: false,
                    prev_root_xy: None,
                    stride_phase: 0.0,
                    stride_amp: 0.0,
                });

            let curr_xy = [actor_snap.root.position[0], actor_snap.root.position[1]];
            let dist_xy = preview
                .prev_root_xy
                .map_or(0.0, |prev| (curr_xy[0] - prev[0]).hypot(curr_xy[1] - prev[1]));
            preview.prev_root_xy = Some(curr_xy);

            let mut effective_layers = layers;
            let mut eval_posture = actor_posture;

            if has_active_bclip {
                // Real .bclip takes full precedence without procedural posture/walk interference.
                preview.target_posture = actor_posture;
                preview.last_overrides = posture_base_pose_overrides(skel, actor_posture);
                preview.blending_posture = false;
                preview.stride_amp = 0.0;
            } else {
                // Smooth posture crossfade across posture changes when no .bclip is loaded.
                if actor_posture != preview.target_posture {
                    preview.from_overrides = preview.last_overrides.clone();
                    preview.target_posture = actor_posture;
                    preview.crossfade_elapsed_sec = 0.0;
                    preview.crossfade_duration_sec =
                        incoming_edge_crossfade.unwrap_or(DEFAULT_POSTURE_CROSSFADE_SEC);
                    preview.blending_posture = true;
                }
                if preview.blending_posture {
                    preview.crossfade_elapsed_sec += dt_sec;
                    let raw_t = (preview.crossfade_elapsed_sec
                        / preview.crossfade_duration_sec.max(1e-3))
                    .clamp(0.0, 1.0);
                    let alpha = smoothstep(raw_t);
                    let to_overrides = posture_base_pose_overrides(skel, preview.target_posture);
                    let blended = blend_posture_overrides(
                        &preview.from_overrides,
                        &to_overrides,
                        skel,
                        alpha,
                    );
                    preview.last_overrides = blended.clone();
                    if raw_t >= 1.0 {
                        preview.blending_posture = false;
                    }
                    effective_layers.push(PoseOverrideLayer {
                        additive: false,
                        weight: 1.0,
                        overrides: blended,
                    });
                    // Evaluate on Standing base so the blended posture layer is applied cleanly once.
                    eval_posture = PostureState::Standing;
                } else {
                    preview.last_overrides = posture_base_pose_overrides(skel, actor_posture);
                }

                // Lightweight procedural walk cycle during Stage 1 approach (`NavigateToAnchor`).
                let approaching_move =
                    (is_approaching || prev_is_approaching) && dist_xy.is_finite() && dist_xy > 0.002;
                if approaching_move {
                    preview.stride_phase += dist_xy * 4.5;
                    preview.stride_amp = (preview.stride_amp + dt_sec * 6.0).min(1.0);
                } else {
                    preview.stride_amp = (preview.stride_amp - dt_sec * 5.0).max(0.0);
                }
                if preview.stride_amp > 1e-4 {
                    effective_layers.push(build_procedural_walk_layer(
                        preview.stride_phase,
                        preview.stride_amp,
                    ));
                }
            }

            let mut pose = if has_active_bclip && chosen_scene.tags.iter().any(|t| t == "shared_origin") {
                use backlot_stage::pose_eval::{
                    evaluate_shared_origin_stack_into, PoseEvalScratch, PoseLayerStackInput,
                };
                evaluate_shared_origin_stack_into(
                    &mut PoseEvalScratch::default(),
                    &PoseLayerStackInput {
                        role: role_name,
                        actor: actor_h,
                        root: actor_snap.root,
                        skel,
                        posture: eval_posture,
                        base_layers: &effective_layers,
                        pre_expr_ik_layer: None,
                        additive_layers: &[],
                        pelvis_offset_m: pelvis_off,
                        ik_pins: &pins,
                        effectors: &[],
                        reactive_layers: &[],
                        facial_state: Default::default(),
                        facial_layers: &[],
                    },
                )
            } else {
                evaluate_actor_rig_pose_with_layers(
                    role_name,
                    actor_h,
                    actor_snap.root,
                    skel,
                    eval_posture,
                    &effective_layers,
                    pelvis_off,
                    &pins,
                )
            };
            pose.posture = actor_posture;
            let vol = if actor_h == initiator {
                build_studio_actor_volume(&pose, skel, directional_a, req.actor_a_refit_mode)
            } else if actor_h == target {
                build_studio_actor_volume(&pose, skel, directional_b, req.actor_b_refit_mode)
            } else {
                ActorBodyVolume::from_rig_pose(&pose, skel)
            };
            poses.push(pose);
            volumes.push(vol);
        }

        prev_playing_node = is_playing.then(|| active_node.clone());
        prev_is_approaching = is_approaching;

        let expected_contacts = build_studio_expected_contacts(
            current_spec_node,
            &studio_snapshot,
            chosen_pack_id,
            &runner_windows,
            scene_profile,
            &role_order,
            &active_ik,
            &role_handles,
        );
        let mut penetrations = Vec::new();
        for i in 0..volumes.len() {
            for j in (i + 1)..volumes.len() {
                penetrations.extend(check_actor_pair_penetrations(
                    &volumes[i],
                    &volumes[j],
                    &expected_contacts,
                ));
            }
        }
        penetrations.sort_by(|a, b| b.depth_mm.total_cmp(&a.depth_mm));

        // Populate AlignmentProbeReport truthfully with pre-IK nudges (never shifting joints after IK).
        let rate_scale = 0.70 + 0.80 * req.intensity.clamp(0.0, 1.0);
        let t_sec = (snap.sim_time_sec as f32) * rate_scale;
        let idle_bob = 0.01 * (t_sec * 2.0).sin();
        let idle_offset = [0.0, -0.32, -0.40 + idle_bob];
        let mut hit_flash = runner_windows
            .iter()
            .any(|w| w.kind == ActionWindowKind::Hit);

        let (frame_sep, ik_weight, target_offset, comp_enabled, generic_env) =
            match active_node.as_str() {
                "stage1: walk_approach" => (live_sep, 0.0, [0.0, -0.32, -0.40], false, 0.0),
                "approach_grab" => {
                    let dur = current_spec_node.map_or(1.4, |n| n.duration_sec.max(0.1));
                    let p = (node_t / (dur * 0.45).max(0.3)).clamp(0.0, 1.0);
                    let ease = smoothstep(p);
                    let hand_z_off = -0.35 * (1.0 - ease);
                    let hand_y_off = -0.22 * (1.0 - ease);
                    (
                        base_sep,
                        ease,
                        [0.0, hand_y_off, hand_z_off],
                        req.allow_pelvis_compensation && ease > 0.15,
                        0.0,
                    )
                }
                "pin_hold" => {
                    let osc_y = 0.025 * (t_sec * 4.2).sin();
                    let osc_z = 0.020 * (t_sec * 3.1).cos();
                    (
                        base_sep + osc_y,
                        1.0,
                        [0.0, 0.0, osc_z],
                        req.allow_pelvis_compensation,
                        0.0,
                    )
                }
                "jab_lead" => {
                    let dur = current_spec_node.map_or(0.8, |n| n.duration_sec.max(0.1));
                    let phase = (node_t / dur).clamp(0.0, 1.0);
                    let strike = (phase * std::f32::consts::PI).sin().powf(2.0);
                    hit_flash = hit_flash || (0.35..=0.58).contains(&phase);
                    let recoil = if (0.42..=0.78).contains(&phase) {
                        0.08 * ((0.78 - phase) / 0.36)
                    } else {
                        0.0
                    };
                    let hand_y = -0.35 * (1.0 - strike);
                    let hand_z = -0.10 * (1.0 - strike) + 0.18 * strike;
                    (
                        base_sep + 0.06 + recoil,
                        strike,
                        [0.0, hand_y, hand_z],
                        req.allow_pelvis_compensation,
                        0.0,
                    )
                }
                "cross_body" => {
                    let dur = current_spec_node.map_or(0.9, |n| n.duration_sec.max(0.1));
                    let phase = (node_t / dur).clamp(0.0, 1.0);
                    let strike = (phase * std::f32::consts::PI).sin().powf(2.0);
                    hit_flash = hit_flash || (0.38..=0.65).contains(&phase);
                    let recoil = if (0.42..=0.82).contains(&phase) {
                        0.14 * ((0.82 - phase) / 0.40)
                    } else {
                        0.0
                    };
                    let hand_y = -0.40 * (1.0 - strike);
                    let hand_z = -0.18 * (1.0 - strike) - 0.06 * strike;
                    (
                        base_sep + recoil,
                        strike,
                        [0.0, hand_y, hand_z],
                        req.allow_pelvis_compensation,
                        0.0,
                    )
                }
                "uppercut_finish" => {
                    let dur = current_spec_node.map_or(1.1, |n| n.duration_sec.max(0.1));
                    let phase = (node_t / dur).clamp(0.0, 1.0);
                    let strike = (phase * std::f32::consts::PI).sin().powf(1.6);
                    hit_flash = hit_flash || (0.36..=0.60).contains(&phase);
                    let recoil = if (0.40..=0.90).contains(&phase) {
                        0.22 * ((0.90 - phase) / 0.50)
                    } else {
                        0.0
                    };
                    let hand_y = -0.30 * (1.0 - strike);
                    let hand_z = -0.42 * (1.0 - strike) + 0.22 * strike;
                    (
                        base_sep - 0.04 + recoil,
                        strike,
                        [0.0, hand_y, hand_z],
                        req.allow_pelvis_compensation,
                        0.0,
                    )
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
                            (skel_a.shoulder_height_mm as u32 + skel_a.heel_offset_mm as u32)
                                as f32
                                / 1000.0;
                        let b_shoulder_z =
                            (skel_b.shoulder_height_mm as u32 + skel_b.heel_offset_mm as u32)
                                as f32
                                / 1000.0;
                        let arm_len = (skel_a.arm_span_mm as f32 / 1000.0) * 0.42;
                        let mut sep = base_sep.max(0.30);
                        if let Some(bp) = node
                            .clips
                            .iter()
                            .find(|c| c.role == first_slot)
                            .or_else(|| node.clips.first())
                            .and_then(|c| c.bclip_path.as_deref())
                        {
                            if let Some(bclip) = clip_lib.get_for_pack(Some(chosen_pack_id), bp) {
                                if let Some(rm) = &bclip.root_motion {
                                    let fps = bclip.header.fps.max(1) as f32;
                                    let frame_idx = ((node_t * fps).floor() as usize)
                                        .min(rm.len().saturating_sub(1));
                                    let root_y_disp: f32 =
                                        rm.iter().take(frame_idx + 1).map(|s| s.delta_m[1]).sum();
                                    sep = (sep - root_y_disp).max(0.32);
                                }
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
                                    (arm_len * 0.38).min(max_clear_y)
                                        + 0.025 * (node_t * 3.4).sin(),
                                    a_shoulder_z - 0.14 + 0.025 * (node_t * 2.6).cos(),
                                    sep,
                                )
                            } else {
                                (
                                    (arm_len * 0.34).min(max_clear_y)
                                        + 0.035 * (node_t * 4.0).sin(),
                                    a_shoulder_z - 0.22 + 0.04 * (node_t * 3.2).cos(),
                                    sep,
                                )
                            };

                        let goal_off = [0.0, hand_y - sep_out, hand_z - b_shoulder_z];
                        let base_off = lerp3(idle_offset, goal_off, env);

                        if let Some(pin) = node.ik_pins.first() {
                            let raw_w =
                                sample_weight_curve(&pin.weight_curve, node_t).clamp(0.0, 1.0);
                            let start_w =
                                sample_weight_curve(&pin.weight_curve, 0.0).clamp(0.0, 1.0);
                            let end_w =
                                sample_weight_curve(&pin.weight_curve, dur).clamp(0.0, 1.0);
                            let pin_ease_in = if start_w > 0.5 { ease_in } else { 1.0 };
                            let pin_ease_out = if !node.looping && end_w > 0.5 {
                                ease_out
                            } else {
                                1.0
                            };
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

        // Pre-IK nudge passed BEFORE solve_pair_alignment_probe (never shift 2D joints post-IK!).
        let pre_ik_offset = if active_scene_id.is_some() && !is_approaching {
            [
                target_offset[0] + applied_nudge.dx_m,
                target_offset[1] + applied_nudge.dy_m,
                target_offset[2] + applied_nudge.dz_m,
            ]
        } else {
            target_offset
        };

        let mut ik_report = solve_pair_alignment_probe(
            skel_a,
            skel_b,
            frame_sep,
            0.0,
            comp_enabled,
            req.max_knee_flex_deg,
            pre_ik_offset,
        );
        let effective_separation_m = ik_report.effective_separation_m;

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

        if init_y.abs() > 1e-4 {
            for (_, pt) in &mut ik_report.actor_a_joints_2d {
                pt[0] += init_y;
            }
            for (_, pt) in &mut ik_report.actor_b_joints_2d {
                pt[0] += init_y;
            }
        }

        let active_windows: Vec<String> = runner_windows
            .iter()
            .map(|w| match w.kind {
                ActionWindowKind::Hit => "Hit".to_string(),
                ActionWindowKind::Parry => "Parry".to_string(),
                ActionWindowKind::BranchInput => "BranchInput".to_string(),
            })
            .collect();
        let active_window_actions: Vec<ActiveWindowInfo> = runner_windows
            .iter()
            .map(|w| ActiveWindowInfo {
                kind: format!("{:?}", w.kind),
                role: w.role.clone(),
                input_action: w.input_action.clone(),
            })
            .collect();

        let corridor_telemetry: BTreeMap<String, CorridorContactTelemetry> = active_scene_id
            .map(|sid| runner.all_corridor_telemetry(sid).into_iter().collect())
            .unwrap_or_default();

        let (foot_lock_l, foot_lock_r) = {
            let bclip_sample = current_spec_node.and_then(|node| {
                let bp = node
                    .clips
                    .iter()
                    .find(|c| c.role == first_slot)
                    .or_else(|| node.clips.first())
                    .and_then(|c| c.bclip_path.as_deref())?;
                let bclip = clip_lib.get_for_pack(Some(chosen_pack_id), bp)?;
                let curve = foot_lock_cache.get_or_extract(
                    bclip,
                    skel_a,
                    node.posture_for_role(&first_slot),
                );
                Some(curve.sample(node_t, node.looping))
            });
            if let Some((al, ar)) = bclip_sample {
                live_foot_l.alpha = al;
                live_foot_r.alpha = ar;
                (al, ar)
            } else if let Some(pose_a) = poses.first() {
                let find_bone = |bid: u16| {
                    pose_a
                        .bones
                        .iter()
                        .find_map(|&(id, tf)| (id == bid).then_some(tf.position))
                        .unwrap_or(pose_a.root.position)
                };
                let fl = find_bone(backlot_bridge::bones::SKEL_L_FOOT);
                let fr = find_bone(backlot_bridge::bones::SKEL_R_FOOT);
                let pel = find_bone(backlot_bridge::bones::SKEL_PELVIS);
                let sp3 = find_bone(backlot_bridge::bones::SKEL_SPINE3);
                let heel_m = (skel_a.heel_offset_mm as f32 / 1000.0).clamp(0.0, 0.25);
                let min_sole = (fl[2] - heel_m).min(fr[2] - heel_m);
                let spine_span = (sp3[2] - pel[2]).abs();
                let eligible = is_posture_foot_lock_eligible(
                    Some(pose_a.posture),
                    min_sole,
                    Some(spine_span),
                );
                let al = live_foot_l.step(fl.into(), 0.0, heel_m, eligible, dt_sec);
                let ar = live_foot_r.step(fr.into(), 0.0, heel_m, eligible, dt_sec);
                (al, ar)
            } else {
                (0.0, 0.0)
            }
        };

        let corridor_overlays = build_corridor_overlays_for_frame(
            current_spec_node,
            &loaded.packs,
            chosen_pack_id,
            &poses,
        );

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
            poses,
            volumes,
            penetrations,
            active_windows,
            active_window_actions,
            active_keyframes,
            active_override,
            anchor_kind: resolved_anchor_kind.clone(),
            effective_separation_m,
            corridor_telemetry,
            foot_lock_l,
            foot_lock_r,
            corridor_overlays,
        });
    }

    Ok(SimResponse {
        scene_id,
        full_scene_id: scene_full_id,
        pack_id: chosen_pack_id.to_string(),
        capture_radius_m,
        capture_radius_auto,
        anchor: anchor_view,
        frames,
        hash_a: format!("{:08x}", skel_a.hash & 0xFFFF_FFFF),
        hash_b: format!("{:08x}", skel_b.hash & 0xFFFF_FFFF),
        directional_a,
        directional_b,
        final_leaked_dicts: bridge.loaded_dict_count(),
        final_unclosed_outfits: bridge.unclosed_appearance_snapshots(),
        final_active_cameras: bridge.active_camera_count(),
        final_leaked_props: bridge.active_prop_count(),
        active_overrides,
        layer_traces: captured_layer_traces.into_values().collect(),
    })
}

pub fn handle_audit_api(pack_path: &Path, req: AuditRequest) -> Result<AuditReport, String> {
    let loaded = load_studio_packs_with_dirs(pack_path)?;
    if loaded.packs.iter().all(|p| p.scenes.is_empty()) {
        return Err("pack defines no scenes to audit (override/layer-only pack)".into());
    }

    let config = AuditConfig {
        mode: req.mode,
        profile: req.profile,
        budgets: req.budgets.unwrap_or_default(),
        capture_keyframes: req.capture_keyframes.unwrap_or(true),
        sample_stride_ticks: 45,
        pack_base_dirs: loaded.pack_base_dirs.clone(),
        ..AuditConfig::default()
    };

    let clip_lib = load_bclip_library_for_packs(&loaded.packs, &loaded.pack_base_dirs);

    if let Some(sid) = req.scene_id.as_deref().filter(|s| !s.trim().is_empty()) {
        let (pack, scene) = resolve_scene_in_packs(&loaded.packs, sid.trim())?;
        let scene_res = audit_scene(&loaded.packs, &pack.pack.id, scene, Some(&clip_lib), &config);
        let total_pairs = scene_res.total_pairs;
        let passed_pairs = scene_res.passed_pairs;
        let failed_pairs = total_pairs.saturating_sub(passed_pairs);
        return Ok(AuditReport {
            mode: config.mode,
            budgets: config.budgets,
            passed: failed_pairs == 0,
            total_scenes: 1,
            total_pairs,
            passed_pairs,
            failed_pairs,
            scenes: vec![scene_res],
            stage1_ik_layer: config.stage1_ik_layer,
            canonical_pelvis: config.canonical_pelvis,
            blend_clearance: config.blend_clearance,
        });
    }

    Ok(audit_pack_set(&loaded.packs, Some(&clip_lib), &config))
}

fn resolve_scene_hash_for_nudge(pack_path: &Path, scene_id: &str) -> u64 {
    if scene_id.contains(':') {
        return hash_canonical_str(scene_id);
    }
    if let Ok(loaded) = load_studio_packs_with_dirs(pack_path) {
        if let Ok((pack, scene)) = resolve_scene_in_packs(&loaded.packs, scene_id) {
            return hash_canonical_str(&format!("{}:{}", pack.pack.id, scene.id));
        }
    }
    hash_canonical_str(scene_id)
}

fn nudge_store_path(pack_path: &Path) -> PathBuf {
    studio_base_dir(pack_path).join(NUDGE_STORE_FILENAME)
}

pub fn handle_get_nudge_api(
    pack_path: &Path,
    scene_id: &str,
    skel_a: u64,
    skel_b: u64,
) -> Result<GetNudgeResponse, String> {
    let path = nudge_store_path(pack_path);
    let store = AlignmentNudgeStore::load_or_default(&path).map_err(|e| e.to_string())?;
    let scene_hash = resolve_scene_hash_for_nudge(pack_path, scene_id);
    let key = NudgeKey {
        scene_hash,
        skel_a,
        skel_b,
    };
    let n = store.get(key);
    let found = !n.is_zero();
    Ok(GetNudgeResponse {
        path: path.display().to_string(),
        count: store.len(),
        found,
        scene_hash,
        skel_a,
        skel_b,
        nudge: NudgePayload {
            dx_mm: (n.dx_m * 1000.0 * 10.0).round() / 10.0,
            dy_mm: (n.dy_m * 1000.0 * 10.0).round() / 10.0,
            dz_mm: (n.dz_m * 1000.0 * 10.0).round() / 10.0,
            yaw_deg: (n.yaw_rad.to_degrees() * 10.0).round() / 10.0,
        },
    })
}

pub fn handle_save_nudge_api(
    pack_path: &Path,
    default_ipc_port: u16,
    req: SaveNudgeRequest,
) -> Result<SaveNudgeResponse, String> {
    if req.scene_id.trim().is_empty() {
        return Err("scene_id is required".into());
    }
    let path = nudge_store_path(pack_path);
    let mut store = AlignmentNudgeStore::load_or_default(&path).map_err(|e| e.to_string())?;

    let skel_a = req.skel_a.unwrap_or_else(|| {
        metrics_from_height_cm(
            req.actor_a_cm.unwrap_or(196.0),
            req.actor_a_build.unwrap_or_default(),
        )
        .hash
    });
    let skel_b = req.skel_b.unwrap_or_else(|| {
        metrics_from_height_cm(
            req.actor_b_cm.unwrap_or(152.0),
            req.actor_b_build.unwrap_or_default(),
        )
        .hash
    });
    let scene_hash = resolve_scene_hash_for_nudge(pack_path, req.scene_id.trim());
    let nudge = AlignmentNudge {
        dx_m: req.dx_mm / 1000.0,
        dy_m: req.dy_mm / 1000.0,
        dz_m: req.dz_mm / 1000.0,
        yaw_rad: req.yaw_deg.to_radians(),
    };
    store.set(
        NudgeKey {
            scene_hash,
            skel_a,
            skel_b,
        },
        nudge,
    );
    store.save_atomic(&path).map_err(|e| e.to_string())?;

    let saved = store.get(NudgeKey {
        scene_hash,
        skel_a,
        skel_b,
    });
    let mut ipc_forwarded = false;
    let mut ipc_error = None;
    if req.push_ipc {
        let port = req.ipc_port.unwrap_or(default_ipc_port);
        match send_studio_ipc(
            port,
            &StudioIpcRequest::SetNudge {
                scene_id: req.scene_id.trim().to_string(),
                dy_mm: req.dy_mm,
                dz_mm: req.dz_mm,
            },
        ) {
            Ok(StudioIpcResponse::NudgeAck { .. }) => {
                ipc_forwarded = true;
            }
            Ok(StudioIpcResponse::Error { message }) => {
                ipc_error = Some(message);
            }
            Ok(other) => {
                ipc_error = Some(format!("unexpected IPC response: {other:?}"));
            }
            Err(e) => {
                ipc_error = Some(e);
            }
        }
    }

    Ok(SaveNudgeResponse {
        ok: true,
        path: path.display().to_string(),
        count: store.len(),
        scene_hash,
        skel_a,
        skel_b,
        nudge: NudgePayload {
            dx_mm: saved.dx_m * 1000.0,
            dy_mm: saved.dy_m * 1000.0,
            dz_mm: saved.dz_m * 1000.0,
            yaw_deg: saved.yaw_rad.to_degrees(),
        },
        ipc_forwarded,
        ipc_error,
    })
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
    handle_clip_sample_frame_api(pack_path, rel_path, None, time_sec)
}

fn handle_clip_sample_frame_api(
    pack_path: &Path,
    rel_path: &str,
    frame_opt: Option<u32>,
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

    let fps = clip.header.fps.max(1) as f32;
    let max_frame = clip.header.frame_count.saturating_sub(1);
    let effective_time = match frame_opt {
        Some(f) => {
            let clamped = f.min(max_frame);
            (clamped as f32) / fps
        }
        None => time_sec,
    };
    let pose = clip.sample(effective_time);
    let sampled_frame = frame_opt
        .map(|f| f.min(max_frame))
        .unwrap_or_else(|| ((pose.time_sec * fps).round() as u32).min(max_frame));

    let bone_samples = pose
        .bone_poses
        .iter()
        .map(|bp| ClipBoneSampleSummary {
            bone_id: bp.bone_id,
            bone_name: bone_id_to_name(bp.bone_id)
                .map(str::to_string)
                .unwrap_or_else(|| format!("bone_{}", bp.bone_id)),
            translation: bp.local_translation,
            rotation: bp.local_rotation,
            weight: bp.weight,
        })
        .collect();

    let flags = ClipFlagsView {
        bits: clip.header.flags.bits(),
        looping: clip.header.flags.contains(BclipFlags::LOOPING),
        has_root_motion: clip.header.flags.contains(BclipFlags::HAS_ROOT_MOTION),
        additive: clip.header.flags.contains(BclipFlags::ADDITIVE),
    };
    let root_motion_delta = pose.root_motion_delta;
    let foot_lock = extract_foot_lock_curve(&clip, SkeletonMetrics::preset_average(), None);

    Ok(ClipSampleResponse {
        rel_path: rel_path.to_string(),
        fps: clip.header.fps,
        frame_count: clip.header.frame_count,
        duration_ms: clip.header.duration_ms,
        sampled_frame,
        flags,
        markers: clip.markers,
        root_motion_delta,
        bone_samples,
        track_names,
        pose,
        foot_lock,
    })
}

fn send_studio_ipc(port: u16, req: &StudioIpcRequest) -> Result<StudioIpcResponse, String> {
    backlot_runtime::send_ipc_request(port, req, std::time::Duration::from_millis(250))
}

pub fn handle_live_status_api(port: u16) -> LiveIpcStatusResponse {
    match send_studio_ipc(port, &StudioIpcRequest::GetStatus) {
        Ok(StudioIpcResponse::Status(status)) => LiveIpcStatusResponse {
            connected: true,
            port,
            status: Some(status),
        },
        _ => LiveIpcStatusResponse {
            connected: false,
            port,
            status: None,
        },
    }
}

pub fn handle_live_snapshot_api(port: u16) -> LiveSnapshotApiResponse {
    match send_studio_ipc(port, &StudioIpcRequest::GetLiveSnapshot) {
        Ok(StudioIpcResponse::LiveSnapshot(snapshot)) => LiveSnapshotApiResponse {
            connected: true,
            port,
            snapshot: Some(snapshot),
            error: None,
        },
        Ok(StudioIpcResponse::Error { message }) => LiveSnapshotApiResponse {
            connected: true,
            port,
            snapshot: None,
            error: Some(message),
        },
        Ok(other) => LiveSnapshotApiResponse {
            connected: true,
            port,
            snapshot: None,
            error: Some(format!("unexpected IPC response: {other:?}")),
        },
        Err(e) => LiveSnapshotApiResponse {
            connected: false,
            port,
            snapshot: None,
            error: Some(e),
        },
    }
}

pub fn handle_live_dump_api(
    default_ipc_port: u16,
    req: LiveDumpRequest,
) -> Result<LiveDumpResponse, String> {
    let port = req.port.unwrap_or(default_ipc_port);
    match send_studio_ipc(port, &StudioIpcRequest::TriggerDump { kind: req.kind }) {
        Ok(StudioIpcResponse::DumpQueued { dump, output_path }) => Ok(LiveDumpResponse {
            ok: true,
            port,
            dump,
            output_path,
        }),
        Ok(StudioIpcResponse::Error { message }) => Err(message),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}")),
        Err(e) => Err(e),
    }
}

pub fn handle_live_telemetry_api(port: u16) -> LiveTelemetryApiResponse {
    match send_studio_ipc(port, &StudioIpcRequest::GetLiveTelemetry) {
        Ok(StudioIpcResponse::LiveTelemetry(telemetry)) => LiveTelemetryApiResponse {
            connected: true,
            port,
            telemetry: Some(telemetry),
            error: None,
        },
        Ok(StudioIpcResponse::Error { message }) => LiveTelemetryApiResponse {
            connected: true,
            port,
            telemetry: None,
            error: Some(message),
        },
        Ok(other) => LiveTelemetryApiResponse {
            connected: true,
            port,
            telemetry: None,
            error: Some(format!("unexpected IPC response: {other:?}")),
        },
        Err(e) => LiveTelemetryApiResponse {
            connected: false,
            port,
            telemetry: None,
            error: Some(e),
        },
    }
}

pub fn handle_live_selftest_api(port: u16) -> LiveSelfTestApiResponse {
    match send_studio_ipc(port, &StudioIpcRequest::GetBootSelfTest) {
        Ok(StudioIpcResponse::BootSelfTest(selftest)) => LiveSelfTestApiResponse {
            connected: true,
            port,
            selftest: Some(selftest),
            error: None,
        },
        Ok(StudioIpcResponse::Error { message }) => LiveSelfTestApiResponse {
            connected: true,
            port,
            selftest: None,
            error: Some(message),
        },
        Ok(other) => LiveSelfTestApiResponse {
            connected: true,
            port,
            selftest: None,
            error: Some(format!("unexpected IPC response: {other:?}")),
        },
        Err(e) => LiveSelfTestApiResponse {
            connected: false,
            port,
            selftest: None,
            error: Some(e),
        },
    }
}

pub fn handle_live_profiler_api(port: u16) -> LiveProfilerApiResponse {
    let mut summary = None;
    let mut plugins = Vec::new();
    let mut errors = Vec::new();

    match send_studio_ipc(port, &StudioIpcRequest::GetPerfSummary) {
        Ok(StudioIpcResponse::PerfSummary(s)) => summary = Some(s),
        Ok(StudioIpcResponse::Error { message }) => errors.push(message),
        Ok(other) => errors.push(format!("unexpected IPC response: {other:?}")),
        Err(e) => {
            return LiveProfilerApiResponse {
                connected: false,
                port,
                summary: None,
                plugins: Vec::new(),
                error: Some(e),
            };
        }
    }

    match send_studio_ipc(port, &StudioIpcRequest::GetProfilerStats) {
        Ok(StudioIpcResponse::ProfilerStats { entries }) => plugins = entries,
        Ok(StudioIpcResponse::Error { message }) => errors.push(message),
        Ok(other) => errors.push(format!("unexpected IPC response: {other:?}")),
        Err(e) => errors.push(e),
    }

    LiveProfilerApiResponse {
        connected: true,
        port,
        summary,
        plugins,
        error: if errors.is_empty() {
            None
        } else {
            Some(errors.join("; "))
        },
    }
}

pub fn handle_live_logs_api(
    port: u16,
    after_seq: u64,
    min_level: Option<String>,
    limit: usize,
) -> LiveLogsApiResponse {
    match send_studio_ipc(
        port,
        &StudioIpcRequest::GetLiveLogs {
            after_seq,
            min_level,
            limit,
        },
    ) {
        Ok(StudioIpcResponse::LiveLogs {
            entries,
            latest_seq,
        }) => LiveLogsApiResponse {
            connected: true,
            port,
            entries,
            latest_seq,
            error: None,
        },
        Ok(StudioIpcResponse::Error { message }) => LiveLogsApiResponse {
            connected: true,
            port,
            entries: Vec::new(),
            latest_seq: after_seq,
            error: Some(message),
        },
        Ok(other) => LiveLogsApiResponse {
            connected: true,
            port,
            entries: Vec::new(),
            latest_seq: after_seq,
            error: Some(format!("unexpected IPC response: {other:?}")),
        },
        Err(e) => LiveLogsApiResponse {
            connected: false,
            port,
            entries: Vec::new(),
            latest_seq: after_seq,
            error: Some(e),
        },
    }
}

pub fn handle_live_streaming_api(port: u16) -> LiveStreamingApiResponse {
    match send_studio_ipc(port, &StudioIpcRequest::GetStreamingStats) {
        Ok(StudioIpcResponse::StreamingStats(streaming)) => LiveStreamingApiResponse {
            connected: true,
            port,
            streaming: Some(streaming),
            error: None,
        },
        Ok(StudioIpcResponse::Error { message }) => LiveStreamingApiResponse {
            connected: true,
            port,
            streaming: None,
            error: Some(message),
        },
        Ok(other) => LiveStreamingApiResponse {
            connected: true,
            port,
            streaming: None,
            error: Some(format!("unexpected IPC response: {other:?}")),
        },
        Err(e) => LiveStreamingApiResponse {
            connected: false,
            port,
            streaming: None,
            error: Some(e),
        },
    }
}

pub fn handle_live_jump_api(
    default_ipc_port: u16,
    req: LiveJumpRequest,
) -> Result<LiveActionResponse, String> {
    let port = req.port.unwrap_or(default_ipc_port);
    match send_studio_ipc(
        port,
        &StudioIpcRequest::JumpToNode {
            scene_id: req.scene_id,
            node_id: req.node_id,
            match_mode: req.match_mode,
        },
    ) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => Ok(LiveActionResponse {
            ok,
            port,
            message,
        }),
        Ok(StudioIpcResponse::Error { message }) => Err(message),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}")),
        Err(e) => Err(e),
    }
}

pub fn handle_live_reload_api(
    default_ipc_port: u16,
    req: LiveReloadRequest,
) -> Result<LiveActionResponse, String> {
    let port = req.port.unwrap_or(default_ipc_port);
    match send_studio_ipc(port, &StudioIpcRequest::HotReloadPacks) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => Ok(LiveActionResponse {
            ok,
            port,
            message,
        }),
        Ok(StudioIpcResponse::Error { message }) => Err(message),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}")),
        Err(e) => Err(e),
    }
}

pub fn handle_live_garment_api(
    default_ipc_port: u16,
    req: LiveGarmentRequest,
) -> Result<LiveActionResponse, String> {
    let port = req.port.unwrap_or(default_ipc_port);
    match send_studio_ipc(
        port,
        &StudioIpcRequest::SetGarmentState {
            actor_raw: req.actor_raw,
            slot: req.slot,
            state: req.state,
        },
    ) {
        Ok(StudioIpcResponse::ActionAck { ok, message }) => Ok(LiveActionResponse {
            ok,
            port,
            message,
        }),
        Ok(StudioIpcResponse::Error { message }) => Err(message),
        Ok(other) => Err(format!("unexpected IPC response: {other:?}")),
        Err(e) => Err(e),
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

fn json_ok_tuple<T: Serialize>(value: &T) -> (&'static str, &'static str, Vec<u8>) {
    match serde_json::to_vec(value) {
        Ok(json) => ("200 OK", "application/json", json),
        Err(e) => json_err_tuple("500 Internal Server Error", e.to_string()),
    }
}

fn json_err_tuple(
    status: &'static str,
    message: impl AsRef<str>,
) -> (&'static str, &'static str, Vec<u8>) {
    let payload = serde_json::json!({ "error": message.as_ref() });
    let json = serde_json::to_vec(&payload)
        .unwrap_or_else(|_| b"{\"error\":\"internal error\"}".to_vec());
    (status, "application/json", json)
}

fn write_json_error(stream: TcpStream, status: &'static str, message: impl AsRef<str>) {
    let (_, ct, json) = json_err_tuple(status, message);
    write_http(stream, status, ct, &json);
}

fn dispatch_http_request(
    method: &str,
    raw_target: &str,
    body: &[u8],
    pack_path: &Path,
    default_ipc_port: u16,
) -> (&'static str, &'static str, Vec<u8>) {
    let path = raw_target.split('?').next().unwrap_or(raw_target);
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => (
            "200 OK",
            "text/html; charset=utf-8",
            STUDIO_HTML.as_bytes().to_vec(),
        ),
        ("GET", "/studio-prop-tracks.js") => (
            "200 OK",
            "text/javascript; charset=utf-8",
            include_bytes!("studio_prop_tracks.js").to_vec(),
        ),
        ("GET", "/api/prop-study") => (
            "200 OK",
            "application/json",
            studio_prop_tracks::STUDY.to_vec(),
        ),
        ("POST", "/api/prop-sample") => studio_prop_tracks::preview(body),
        ("GET", "/api/pack") => {
            let resp = if default_ipc_port == DEFAULT_STUDIO_IPC_PORT {
                handle_pack_api(pack_path)
            } else {
                handle_pack_api_with_ipc(pack_path, default_ipc_port)
            };
            json_ok_tuple(&resp)
        }
        ("GET", "/api/live-status") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_status_api(port))
        }
        ("GET", "/api/live-snapshot") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_snapshot_api(port))
        }
        ("POST", "/api/live-dump") => match serde_json::from_slice::<LiveDumpRequest>(body) {
            Ok(req) => match handle_live_dump_api(default_ipc_port, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("502 Bad Gateway", err),
            },
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        ("GET", "/api/live-telemetry") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_telemetry_api(port))
        }
        ("GET", "/api/live-selftest") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_selftest_api(port))
        }
        ("GET", "/api/live-profiler") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_profiler_api(port))
        }
        ("GET", "/api/live-logs") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            let after_seq = parse_query_param(raw_target, "after_seq")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let level = parse_query_param(raw_target, "level")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("ALL"));
            let limit = parse_query_param(raw_target, "limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(100)
                .clamp(1, 512);
            json_ok_tuple(&handle_live_logs_api(port, after_seq, level, limit))
        }
        ("GET", "/api/live-streaming") => {
            let port = parse_query_param(raw_target, "port")
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(default_ipc_port);
            json_ok_tuple(&handle_live_streaming_api(port))
        }
        ("POST", "/api/live-jump") => match serde_json::from_slice::<LiveJumpRequest>(body) {
            Ok(req) => match handle_live_jump_api(default_ipc_port, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("502 Bad Gateway", err),
            },
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        ("POST", "/api/live-reload") => {
            let req = if body.iter().all(u8::is_ascii_whitespace) {
                LiveReloadRequest::default()
            } else {
                match serde_json::from_slice::<LiveReloadRequest>(body) {
                    Ok(r) => r,
                    Err(e) => return json_err_tuple("400 Bad Request", e.to_string()),
                }
            };
            match handle_live_reload_api(default_ipc_port, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("502 Bad Gateway", err),
            }
        }
        ("POST", "/api/live-garment") => match serde_json::from_slice::<LiveGarmentRequest>(body) {
            Ok(req) => match handle_live_garment_api(default_ipc_port, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("502 Bad Gateway", err),
            },
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        ("GET", "/api/clips") => json_ok_tuple(&handle_clips_api(pack_path)),
        ("GET", "/api/clip-sample") => {
            let rel = parse_query_param(raw_target, "path").unwrap_or_default();
            let frame_opt =
                parse_query_param(raw_target, "frame").and_then(|s| s.parse::<u32>().ok());
            let t = parse_query_param(raw_target, "time")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0);
            let res = if frame_opt.is_none() {
                handle_clip_sample_api(pack_path, &rel, t)
            } else {
                handle_clip_sample_frame_api(pack_path, &rel, frame_opt, t)
            };
            match res {
                Ok(resp) => json_ok_tuple(&resp),
                Err(e) => json_err_tuple("400 Bad Request", e),
            }
        }
        ("POST", "/api/ik") => match serde_json::from_slice::<IkRequest>(body) {
            Ok(req) => json_ok_tuple(&handle_ik_api(req)),
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        ("POST", "/api/export-body-profile") => {
            match serde_json::from_slice::<ExportBodyProfileRequest>(body) {
                Ok(req) => json_ok_tuple(&handle_export_body_profile_api(req)),
                Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
            }
        }
        ("POST", "/api/sim") => match serde_json::from_slice::<SimRequest>(body) {
            Ok(req) => match handle_sim_api(pack_path, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("400 Bad Request", err),
            },
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        ("POST", "/api/audit") => {
            let req = if body.iter().all(u8::is_ascii_whitespace) {
                AuditRequest::default()
            } else {
                match serde_json::from_slice::<AuditRequest>(body) {
                    Ok(r) => r,
                    Err(e) => return json_err_tuple("400 Bad Request", e.to_string()),
                }
            };
            match handle_audit_api(pack_path, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(err) => json_err_tuple("400 Bad Request", err),
            }
        }
        ("GET", "/api/nudge") => {
            let scene_id = parse_query_param(raw_target, "scene_id").unwrap_or_default();
            let a_cm = parse_query_param(raw_target, "actor_a_cm")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(196.0);
            let b_cm = parse_query_param(raw_target, "actor_b_cm")
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(152.0);
            let a_build = parse_query_param(raw_target, "actor_a_build")
                .and_then(|s| BodyBuild::parse_str(&s))
                .unwrap_or_default();
            let b_build = parse_query_param(raw_target, "actor_b_build")
                .and_then(|s| BodyBuild::parse_str(&s))
                .unwrap_or_default();
            let skel_a = parse_query_param(raw_target, "skel_a")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or_else(|| metrics_from_height_cm(a_cm, a_build).hash);
            let skel_b = parse_query_param(raw_target, "skel_b")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or_else(|| metrics_from_height_cm(b_cm, b_build).hash);

            match handle_get_nudge_api(pack_path, &scene_id, skel_a, skel_b) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(e) => json_err_tuple("500 Internal Server Error", e),
            }
        }
        ("POST", "/api/nudge/save") => match serde_json::from_slice::<SaveNudgeRequest>(body) {
            Ok(req) => match handle_save_nudge_api(pack_path, default_ipc_port, req) {
                Ok(resp) => json_ok_tuple(&resp),
                Err(e) => json_err_tuple("400 Bad Request", e),
            },
            Err(e) => json_err_tuple("400 Bad Request", e.to_string()),
        },
        _ => json_err_tuple("404 Not Found", "not found"),
    }
}

fn handle_connection(stream: TcpStream, pack_path: &Path, default_ipc_port: u16) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(30)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    match read_bounded_line(&mut reader, &mut request_line, MAX_HTTP_LINE_BYTES) {
        Ok(true) if !request_line.is_empty() => {}
        Ok(true) | Err(_) => return,
        Ok(false) => {
            write_json_error(
                stream,
                "431 Request Header Fields Too Large",
                "request line too large",
            );
            return;
        }
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("");
    let raw_target = parts.get(1).copied().unwrap_or("/");

    let mut content_length = 0usize;
    let mut header_lines = 0usize;
    loop {
        header_lines += 1;
        if header_lines > 64 {
            write_json_error(
                stream,
                "431 Request Header Fields Too Large",
                "too many headers",
            );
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
                write_json_error(
                    stream,
                    "431 Request Header Fields Too Large",
                    "header line too large",
                );
                return;
            }
            Err(_) => {
                write_json_error(stream, "400 Bad Request", "malformed headers");
                return;
            }
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = match v.trim().parse() {
                    Ok(n) => n,
                    Err(_) => {
                        write_json_error(stream, "400 Bad Request", "invalid Content-Length");
                        return;
                    }
                };
            }
        }
    }

    if content_length > 2 * 1024 * 1024 {
        write_json_error(stream, "413 Payload Too Large", "payload too large");
        return;
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body).is_err() {
        write_json_error(stream, "400 Bad Request", "truncated body");
        return;
    }

    let (status, content_type, resp_bytes) =
        dispatch_http_request(method, raw_target, &body, pack_path, default_ipc_port);
    write_http(stream, status, content_type, &resp_bytes);
}

struct WorkerGuard(Arc<AtomicUsize>);

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn cmd_studio(args: &[String]) -> ExitCode {
    let mut port: u16 = 7878;
    let mut ipc_port: u16 = DEFAULT_STUDIO_IPC_PORT;
    let mut pack = PathBuf::from("templates/sample-anim-pack/manifest.toml");
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == "--port" {
            port = args[i + 1].parse().unwrap_or(7878);
            i += 2;
        } else if args[i] == "--ipc-port" {
            ipc_port = args[i + 1].parse().unwrap_or(DEFAULT_STUDIO_IPC_PORT);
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
    println!("  IPC Port: {ipc_port}");
    println!("  Press Ctrl+C to stop.");

    let pack_arc = Arc::new(pack);
    let active_workers = Arc::new(AtomicUsize::new(0));

    for stream in listener.incoming().flatten() {
        let cur = active_workers.fetch_add(1, Ordering::Relaxed);
        if cur >= MAX_CONCURRENT_HTTP_WORKERS {
            active_workers.fetch_sub(1, Ordering::Relaxed);
            write_json_error(
                stream,
                "503 Service Unavailable",
                "too many concurrent studio requests",
            );
            continue;
        }
        let pack_ref = Arc::clone(&pack_arc);
        let workers_ref = Arc::clone(&active_workers);
        std::thread::spawn(move || {
            let _guard = WorkerGuard(workers_ref);
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                handle_connection(stream, &pack_ref, ipc_port);
            }));
        });
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::{BclipFlags, BclipHeader, BclipMarkerKind, BclipTrack};

    #[test]
    fn studio_ik_and_sample_scenes_return_valid_invariants() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        for scene_id in ["cqc_wall_pin", "cqc_punch_combo"] {
            let sim = handle_sim_api(
                &pack,
                SimRequest {
                    scene_id: scene_id.into(),
                    hot_reload: true,
                    witness_alert: true,
                    combat_interrupt: true,
                    actor_a_cm: 196.0,
                    actor_b_cm: 152.0,
                    actor_a_build: BodyBuild::Average,
                    actor_b_build: BodyBuild::Average,
                    separation_m: 0.55,
                    max_knee_flex_deg: 48.0,
                    allow_pelvis_compensation: true,
                    intensity: 0.5,
                    ..Default::default()
                },
            )
            .unwrap();
            assert!(
                sim.frames.len() > 180 && sim.frames.len() <= 600,
                "expected dynamic frame count > 180 for {scene_id}, got {}",
                sim.frames.len()
            );
            assert_eq!(sim.final_leaked_dicts, 0, "dict leak in {scene_id}");
            assert_eq!(sim.final_unclosed_outfits, 0, "outfit leak in {scene_id}");
            assert_eq!(sim.final_active_cameras, 0, "camera leak in {scene_id}");
            assert_eq!(sim.final_leaked_props, 0, "prop leak in {scene_id}");
            assert!(
                sim.frames
                    .iter()
                    .any(|f| f.commands.iter().any(|c| c.starts_with("SetCinematicCamera"))),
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
            assert!(
                foot_z <= 0.035,
                "standing foot floated at {foot_z}m in {scene_id}"
            );
            assert!(
                sim.frames.iter().all(|f| !f.ik_report.pole_flip_detected),
                "pole flip detected in {scene_id}"
            );
        }

        // Extreme stress test: 7'0" (213 cm) reaching 3'0" (91 cm) stays clamped & stable.
        let extreme = handle_ik_api(IkRequest {
            actor_a_cm: 213.0,
            actor_b_cm: 91.0,
            actor_a_build: BodyBuild::Average,
            actor_b_build: BodyBuild::Average,
            separation_m: 0.55,
            max_knee_flex_deg: 65.0,
            allow_pelvis_compensation: true,
            ..Default::default()
        });
        assert!(extreme.report.foot_penetration_mm < 1.0);
        assert!(extreme.report.knee_flex_deg <= 65.5);
        assert!(!extreme.report.pole_flip_detected);
        assert_eq!(extreme.poses.len(), 2);
        assert_eq!(extreme.volumes.len(), 2);
        assert_eq!(extreme.poses[0].bones.len(), 22);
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
                && pack_status
                    .scenes
                    .iter()
                    .any(|s| s.full_id == "acme.grappling-core:cqc_wall_pin")
                && pack_status.scenes.iter().any(|s| s.id == "cqc_punch_combo"),
            "expected aggregated scenes from base pack"
        );
        assert_eq!(pack_status.overrides_count, 1);

        let sim = handle_sim_api(
            &packs_dir,
            SimRequest {
                scene_id: "acme.grappling-core:cqc_wall_pin".into(),
                hot_reload: true,
                witness_alert: true,
                combat_interrupt: false,
                actor_a_cm: 196.0,
                actor_b_cm: 152.0,
                actor_a_build: BodyBuild::Average,
                actor_b_build: BodyBuild::Average,
                separation_m: 0.55,
                max_knee_flex_deg: 48.0,
                allow_pelvis_compensation: true,
                intensity: 0.5,
                actor_a_stamina: Some(0.25),
                ..Default::default()
            },
        )
        .unwrap();

        assert!(sim.frames.len() > 180);
        assert_eq!(sim.final_leaked_dicts, 0, "dict leak in multi-pack sim");
        assert_eq!(
            sim.final_unclosed_outfits, 0,
            "outfit leak in multi-pack sim"
        );
        assert_eq!(sim.final_active_cameras, 0, "camera leak in multi-pack sim");
        assert_eq!(sim.final_leaked_props, 0, "prop leak in multi-pack sim");
        assert!(
            sim.frames.iter().any(|f| f.generation == 2),
            "expected hot-reload generation 2 in multi-pack sim"
        );
        assert!(
            sim.active_overrides
                .iter()
                .any(|ov| ov.override_id == "low_stamina_wall_pin"),
            "expected low_stamina_wall_pin override to fire when stamina=0.25"
        );
    }

    #[test]
    fn read_bounded_line_enforces_limit_on_terminated_and_unterminated_lines() {
        let mut cur =
            std::io::Cursor::new(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n".as_slice());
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
                flags: BclipFlags::LOOPING | BclipFlags::HAS_ROOT_MOTION,
                fps: 10,
                bone_count: 1,
                frame_count: 3,
                marker_count: 1,
                reserved: 0,
                duration_ms: 300,
                clip_id_hash: hash_canonical_str("studio_demo_clip"),
            },
            tracks: vec![BclipTrack {
                bone_id: 11816,
                translations: Some(vec![[0.0, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 1.0, 0.0]]),
                rotations: Some(vec![
                    [0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 0.0, 1.0],
                ]),
            }],
            root_motion: Some(vec![
                RootMotionSample {
                    delta_m: [0.0, 0.01, 0.0],
                    delta_yaw_deg: 0.0,
                },
                RootMotionSample {
                    delta_m: [0.0, 0.02, 0.0],
                    delta_yaw_deg: 1.5,
                },
                RootMotionSample {
                    delta_m: [0.0, 0.03, 0.0],
                    delta_yaw_deg: 0.0,
                },
            ]),
            markers: vec![BclipMarker {
                time_ms: 100,
                kind: BclipMarkerKind::Hit,
                name: "jab_peak".into(),
            }],
        };
        fs::write(clips_dir.join("demo.bclip"), clip.to_bytes()).unwrap();

        let list = handle_clips_api(&dir);
        assert_eq!(list.clips.len(), 1);
        assert_eq!(list.clips[0].rel_path, "clips/demo.bclip");

        let sample = handle_clip_sample_api(&dir, "clips/demo.bclip", 0.1).unwrap();
        assert_eq!(sample.track_names, vec!["SKEL_Pelvis"]);
        assert_eq!(sample.pose.bone_poses.len(), 1);
        let tr = sample.pose.bone_poses[0].local_translation.unwrap();
        assert!((tr[1] - 0.5).abs() < 0.01);
        assert!(sample.flags.looping);
        assert!(sample.flags.has_root_motion);
        assert_eq!(sample.markers.len(), 1);
        assert_eq!(sample.markers[0].name, "jab_peak");
        assert!(sample.root_motion_delta.is_some());
        assert_eq!(sample.bone_samples[0].bone_name, "SKEL_Pelvis");

        let frame2 =
            handle_clip_sample_frame_api(&dir, "clips/demo.bclip", Some(2), 0.0).unwrap();
        assert_eq!(frame2.sampled_frame, 2);
        assert!((frame2.bone_samples[0].translation.unwrap()[1] - 1.0).abs() < 0.01);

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
                    actor_a_build: BodyBuild::Average,
                    actor_b_build: BodyBuild::Average,
                    separation_m: 0.55,
                    max_knee_flex_deg: 48.0,
                    allow_pelvis_compensation: true,
                    intensity: 0.5,
                    ..Default::default()
                },
            )
            .unwrap();

            assert!(sim.frames.len() >= 135 && sim.frames.len() <= 600);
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
                    f.ik_report.hand_error_mm < 10.0,
                    "excessive hand IK error in {scene_id} tick {}: {:.2}mm",
                    f.tick,
                    f.ik_report.hand_error_mm
                );
                assert!(
                    f.ik_report.foot_penetration_mm < 1.0,
                    "foot penetration in {scene_id} tick {}: {:.2}mm",
                    f.tick,
                    f.ik_report.foot_penetration_mm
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

    #[test]
    fn empty_scene_override_pack_and_unknown_scene_return_structured_errors() {
        let ov_pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-override-pack/manifest.toml");

        let status = handle_pack_api(&ov_pack);
        assert!(status.ok, "override-only pack must lint clean: {status:?}");
        assert!(status.scenes.is_empty());
        assert_eq!(status.overrides_count, 1);

        let err = handle_sim_api(
            &ov_pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(err.contains("no scenes"));

        let anim_pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");
        let unknown_err = handle_sim_api(
            &anim_pack,
            SimRequest {
                scene_id: "does_not_exist".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(unknown_err.contains("unknown scene_id"));

        // Verify HTTP dispatcher returns 400 application/json {"error": ...} for bad sim/0-scene/404.
        let (st1, ct1, b1) = dispatch_http_request(
            "POST",
            "/api/sim",
            br#"{"scene_id":"does_not_exist"}"#,
            &anim_pack,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(st1, "400 Bad Request");
        assert_eq!(ct1, "application/json");
        let parsed: serde_json::Value = serde_json::from_slice(&b1).unwrap();
        assert!(parsed["error"].as_str().unwrap().contains("unknown scene_id"));

        let (st2, ct2, b2) = dispatch_http_request(
            "POST",
            "/api/sim",
            br#"{"scene_id":"cqc_wall_pin"}"#,
            &ov_pack,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(st2, "400 Bad Request");
        assert_eq!(ct2, "application/json");
        let parsed2: serde_json::Value = serde_json::from_slice(&b2).unwrap();
        assert!(parsed2["error"].as_str().unwrap().contains("no scenes"));

        let (st3, ct3, b3) = dispatch_http_request(
            "GET",
            "/api/nonexistent",
            b"",
            &anim_pack,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(st3, "404 Not Found");
        assert_eq!(ct3, "application/json");
        let parsed3: serde_json::Value = serde_json::from_slice(&b3).unwrap();
        assert_eq!(parsed3["error"].as_str(), Some("not found"));
    }

    #[test]
    fn sim_frame_view_populates_22_bone_poses_14_volumes_and_penetrations() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        let sim = handle_sim_api(
            &pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                actor_a_cm: 180.0,
                actor_b_cm: 180.0,
                actor_a_build: BodyBuild::Heavy,
                actor_b_build: BodyBuild::Heavy,
                separation_m: 0.38,
                ..Default::default()
            },
        )
        .unwrap();

        assert!(sim.anchor.as_ref().is_some_and(|a| a.kind == "wall"));
        let first = &sim.frames[0];
        assert_eq!(first.poses.len(), 2);
        assert_eq!(first.volumes.len(), 2);
        assert_eq!(first.poses[0].bones.len(), 22);
        assert_eq!(first.poses[1].bones.len(), 22);
        assert_eq!(first.anchor_kind.as_deref(), Some("wall"));
        assert!(
            first
                .penetrations
                .iter()
                .any(|p| !p.expected && p.part_a == "belly" && p.depth_mm > 50.0),
            "expected Heavy->Heavy at 0.38m to flag belly penetration: {:?}",
            first.penetrations
        );
        assert!(
            sim.frames
                .iter()
                .any(|f| f.active_windows.iter().any(|w| w == "Parry")),
            "expected Parry window in cqc_wall_pin"
        );
    }

    #[test]
    fn pre_ik_nudge_adjusts_target_without_floating_actor_a_feet() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        let base = handle_sim_api(
            &pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                actor_a_cm: 196.0,
                actor_b_cm: 152.0,
                separation_m: 0.55,
                ..Default::default()
            },
        )
        .unwrap();

        let nudged = handle_sim_api(
            &pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                actor_a_cm: 196.0,
                actor_b_cm: 152.0,
                separation_m: 0.55,
                nudge_dx_mm: 30.0,
                nudge_dy_mm: -40.0,
                nudge_dz_mm: 90.0,
                nudge_yaw_deg: 10.0,
                ..Default::default()
            },
        )
        .unwrap();

        let base_hold = base
            .frames
            .iter()
            .find(|f| f.active_node == "approach_grab" && f.ik_weight > 0.8)
            .expect("base approach_grab IK frame");
        let nudged_hold = nudged
            .frames
            .iter()
            .find(|f| f.tick == base_hold.tick)
            .expect("nudged frame");

        // Feet must stay grounded (<= 35mm), NEVER shifted rigidly upward by +90mm!
        let nudged_foot_z = nudged_hold.ik_report.actor_a_joints_2d[0].1[1];
        assert!(
            nudged_foot_z <= 0.035,
            "nudged foot floated at {nudged_foot_z}m"
        );
        assert!(nudged_hold.ik_report.foot_penetration_mm < 1.0);

        let base_hand_z = base_hold
            .ik_report
            .actor_a_joints_2d
            .iter()
            .find(|(n, _)| n == "hand")
            .unwrap()
            .1[1];
        let nudged_hand_z = nudged_hold
            .ik_report
            .actor_a_joints_2d
            .iter()
            .find(|(n, _)| n == "hand")
            .unwrap()
            .1[1];
        assert!(
            (nudged_hand_z - base_hand_z).abs() > 0.04,
            "expected pre-IK dz nudge to move IK hand target: base={base_hand_z}, nudged={nudged_hand_z}"
        );

        let base_pin = &base_hold.poses[0].ik_pins_applied[0];
        let nudged_pin = &nudged_hold.poses[0].ik_pins_applied[0];
        assert!(
            (nudged_pin.target_world[2] - base_pin.target_world[2] - 0.09).abs() < 1e-3,
            "3D IK pin target_world must shift by +0.09m"
        );
        let l_foot_3d = nudged_hold.poses[0]
            .bones
            .iter()
            .find(|(id, _)| *id == backlot_bridge::bones::SKEL_L_FOOT)
            .unwrap()
            .1
            .position[2];
        assert!(
            l_foot_3d <= 0.04,
            "3D left foot must remain grounded, got {l_foot_3d}m"
        );
    }

    #[test]
    fn studio_audit_api_returns_valid_audit_report_for_sample_anim_pack() {
        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        let report = handle_audit_api(
            &pack,
            AuditRequest {
                mode: AuditMatrixMode::Fast,
                ..Default::default()
            },
        )
        .unwrap();

        assert_eq!(report.mode, AuditMatrixMode::Fast);
        assert_eq!(report.total_scenes, 2);
        assert_eq!(report.total_pairs, 14);
        assert_eq!(report.scenes[0].scene_id, "cqc_wall_pin");
        assert_eq!(report.scenes[1].scene_id, "cqc_punch_combo");
    }

    #[test]
    fn studio_nudge_save_and_load_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_studio_nudge_rt_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let saved = handle_save_nudge_api(
            &dir,
            DEFAULT_STUDIO_IPC_PORT,
            SaveNudgeRequest {
                scene_id: "acme.grappling-core:cqc_wall_pin".into(),
                actor_a_cm: Some(196.0),
                actor_b_cm: Some(152.0),
                dx_mm: 15.0,
                dy_mm: -25.0,
                dz_mm: 40.0,
                yaw_deg: 12.0,
                push_ipc: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(saved.ok);
        assert_eq!(saved.count, 1);

        let skel_a = metrics_from_height_cm(196.0, BodyBuild::Average).hash;
        let skel_b = metrics_from_height_cm(152.0, BodyBuild::Average).hash;
        let loaded =
            handle_get_nudge_api(&dir, "acme.grappling-core:cqc_wall_pin", skel_a, skel_b)
                .unwrap();
        assert!(loaded.found);
        assert!((loaded.nudge.dx_mm - 15.0).abs() < 0.2);
        assert!((loaded.nudge.dy_mm + 25.0).abs() < 0.2);
        assert!((loaded.nudge.dz_mm - 40.0).abs() < 0.2);
        assert!((loaded.nudge.yaw_deg - 12.0).abs() < 0.2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_start_node_jump_and_branch_action_trigger_work() {
        let living_world = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../showcase/living-world/packs/backlot.living-world/manifest.toml");

        let branched = handle_sim_api(
            &living_world,
            SimRequest {
                scene_id: "tense_confrontation".into(),
                trigger_action: Some("deescalate".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            branched
                .frames
                .iter()
                .any(|f| f.active_node == "deescalate_exit"),
            "expected trigger_action=deescalate to branch into deescalate_exit"
        );

        let anim_pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");
        let jumped = handle_sim_api(
            &anim_pack,
            SimRequest {
                scene_id: "cqc_punch_combo".into(),
                start_node: Some("uppercut_finish".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            !jumped.frames.iter().any(|f| f.active_node == "jab_lead"),
            "expected start_node=uppercut_finish to skip jab_lead"
        );
        assert!(
            jumped
                .frames
                .iter()
                .any(|f| f.active_node == "uppercut_finish"),
            "expected uppercut_finish to play"
        );
    }

    #[test]
    fn quarantined_broken_pack_does_not_hide_healthy_packs() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_studio_quarantine_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("healthy")).unwrap();
        fs::create_dir_all(dir.join("broken")).unwrap();

        fs::write(
            dir.join("healthy/manifest.toml"),
            include_str!("../../../templates/sample-anim-pack/manifest.toml"),
        )
        .unwrap();
        fs::write(dir.join("broken/manifest.toml"), "this is = [broken toml\n").unwrap();

        let status = handle_pack_api(&dir);
        assert!(!status.ok);
        assert_eq!(status.quarantined_packs.len(), 1);
        assert!(
            status.scenes.iter().any(|s| s.id == "cqc_wall_pin"),
            "healthy pack scenes must remain visible when sibling pack is quarantined"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn studio_ui_is_offline_and_http_routes_return_json() {
        assert!(!STUDIO_HTML.contains("http://") && !STUDIO_HTML.contains("https://"));
        for route in [
            "/api/pack",
            "/api/sim",
            "/api/ik",
            "/api/audit",
            "/api/nudge",
            "/api/nudge/save",
            "/api/clips",
            "/api/clip-sample",
            "/api/live-status",
            "/api/live-snapshot",
            "/api/live-dump",
            "/api/live-telemetry",
            "/api/live-jump",
            "/api/live-reload",
            "/api/live-selftest",
            "/api/live-profiler",
            "/api/live-logs",
            "/api/live-streaming",
        ] {
            assert!(STUDIO_HTML.contains(route), "studio_ui.html missing route {route}");
        }

        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        let (st_html, ct_html, body_html) =
            dispatch_http_request("GET", "/", b"", &pack, DEFAULT_STUDIO_IPC_PORT);
        assert_eq!(st_html, "200 OK");
        assert!(ct_html.starts_with("text/html"));
        assert!(!body_html.is_empty());

        let (st_pack, ct_pack, body_pack) =
            dispatch_http_request("GET", "/api/pack", b"", &pack, DEFAULT_STUDIO_IPC_PORT);
        assert_eq!(st_pack, "200 OK");
        assert_eq!(ct_pack, "application/json");
        let pack_json: serde_json::Value = serde_json::from_slice(&body_pack).unwrap();
        assert_eq!(pack_json["ok"], true);
        assert_eq!(pack_json["scenes"].as_array().unwrap().len(), 2);

        let (st_sim, ct_sim, body_sim) = dispatch_http_request(
            "POST",
            "/api/sim",
            br#"{"scene_id":"cqc_wall_pin"}"#,
            &pack,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(st_sim, "200 OK");
        assert_eq!(ct_sim, "application/json");
        let sim_json: serde_json::Value = serde_json::from_slice(&body_sim).unwrap();
        assert_eq!(sim_json["scene_id"], "cqc_wall_pin");

        let (st_audit, ct_audit, body_audit) = dispatch_http_request(
            "POST",
            "/api/audit",
            br#"{"mode":"fast","scene_id":"cqc_wall_pin"}"#,
            &pack,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(st_audit, "200 OK");
        assert_eq!(ct_audit, "application/json");
        let audit_json: serde_json::Value = serde_json::from_slice(&body_audit).unwrap();
        assert_eq!(audit_json["total_scenes"], 1);
        assert_eq!(audit_json["total_pairs"], 7);
    }

    #[test]
    fn studio_preview_polish_smooths_posture_crossfade_and_stage1_walk_cycle() {
        use backlot_bridge::bones::{
            SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_THIGH, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT,
            SKEL_R_THIGH, SKEL_SPINE2,
        };
        use backlot_stage::ground_penetration_mm;

        let bone_tf = |pose: &ActorRigPose, id: u16| -> TransformPod {
            pose.bones
                .iter()
                .find(|(bid, _)| *bid == id)
                .map(|(_, tf)| *tf)
                .expect("canonical bone present")
        };
        let dist3 = |a: [f32; 3], b: [f32; 3]| -> f32 {
            let dx = a[0] - b[0];
            let dy = a[1] - b[1];
            let dz = a[2] - b[2];
            (dx * dx + dy * dy + dz * dz).sqrt()
        };
        let quat_angle_deg = |a: [f32; 4], b: [f32; 4]| -> f32 {
            let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3])
                .abs()
                .clamp(0.0, 1.0);
            2.0 * dot.acos().to_degrees()
        };

        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        // 1. Posture crossfade (`standing -> wall` in `cqc_wall_pin`) transitions smoothly across multiple ticks.
        let sim_cf = handle_sim_api(
            &pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                actor_a_cm: 180.0,
                actor_b_cm: 180.0,
                separation_m: 0.55,
                ..Default::default()
            },
        )
        .unwrap();

        let wall_idx = sim_cf
            .frames
            .iter()
            .position(|f| f.poses.get(1).is_some_and(|p| p.posture == PostureState::Wall))
            .expect("expected Standing -> Wall transition in cqc_wall_pin");
        assert!(wall_idx >= 1, "expected Standing frame before Wall");
        let settled_idx = (wall_idx + 20).min(sim_cf.frames.len() - 1);

        // Verify both initiator (actor 0) and target (actor 1) transition smoothly without a 1-tick snap.
        for actor_idx in [0usize, 1usize] {
            let start_spine2 = bone_tf(&sim_cf.frames[wall_idx - 1].poses[actor_idx], SKEL_SPINE2).position;
            let end_spine2 = bone_tf(&sim_cf.frames[settled_idx].poses[actor_idx], SKEL_SPINE2).position;
            let total_spine2 = dist3(start_spine2, end_spine2);

            let start_pelvis = bone_tf(&sim_cf.frames[wall_idx - 1].poses[actor_idx], SKEL_PELVIS).position;
            let end_pelvis = bone_tf(&sim_cf.frames[settled_idx].poses[actor_idx], SKEL_PELVIS).position;
            let total_pelvis = dist3(start_pelvis, end_pelvis);

            assert!(
                total_spine2 > 0.03 && total_pelvis > 0.03,
                "expected measurable standing->wall shift for actor {actor_idx}: spine2={total_spine2:.4}m pelvis={total_pelvis:.4}m"
            );

            let mut max_tick_spine2 = 0.0f32;
            let mut max_tick_pelvis = 0.0f32;
            let mut intermediate_ticks = 0usize;
            for i in wall_idx..=settled_idx {
                let prev_s = bone_tf(&sim_cf.frames[i - 1].poses[actor_idx], SKEL_SPINE2).position;
                let curr_s = bone_tf(&sim_cf.frames[i].poses[actor_idx], SKEL_SPINE2).position;
                max_tick_spine2 = max_tick_spine2.max(dist3(prev_s, curr_s));

                let prev_p = bone_tf(&sim_cf.frames[i - 1].poses[actor_idx], SKEL_PELVIS).position;
                let curr_p = bone_tf(&sim_cf.frames[i].poses[actor_idx], SKEL_PELVIS).position;
                max_tick_pelvis = max_tick_pelvis.max(dist3(prev_p, curr_p));

                let progress = dist3(start_spine2, curr_s) / total_spine2;
                if (0.10..=0.90).contains(&progress) {
                    intermediate_ticks += 1;
                }
            }
            assert!(
                max_tick_spine2 < total_spine2 * 0.25,
                "SKEL_Spine2 snapped in a single tick for actor {actor_idx}: max_step={max_tick_spine2:.4}m / total={total_spine2:.4}m"
            );
            assert!(
                max_tick_pelvis < total_pelvis * 0.25,
                "SKEL_Pelvis snapped in a single tick for actor {actor_idx}: max_step={max_tick_pelvis:.4}m / total={total_pelvis:.4}m"
            );
            assert!(
                intermediate_ticks >= 5,
                "expected posture crossfade across >=5 intermediate ticks for actor {actor_idx}, got {intermediate_ticks}"
            );
        }

        // 2. Stage 1 walk-in (separation_m = 1.4 > capture_radius_m) swings legs cleanly and settles at rest.
        let sim_walk = handle_sim_api(
            &pack,
            SimRequest {
                scene_id: "cqc_wall_pin".into(),
                actor_a_cm: 180.0,
                actor_b_cm: 180.0,
                separation_m: 1.4,
                ..Default::default()
            },
        )
        .unwrap();

        let approach_frames: Vec<&SimFrameView> = sim_walk
            .frames
            .iter()
            .filter(|f| f.active_node == "stage1: walk_approach")
            .collect();
        assert!(
            approach_frames.len() >= 8,
            "expected >=8 Stage 1 approach frames at separation_m=1.4, got {}",
            approach_frames.len()
        );

        let mut max_l_thigh_deg = 0.0f32;
        let mut max_r_thigh_deg = 0.0f32;
        let mut max_knee_split_y = 0.0f32;
        for f in &approach_frames {
            assert!(
                !f.ik_report.pole_flip_detected,
                "pole flip during Stage 1 approach on tick {}",
                f.tick
            );
            assert!(
                f.ik_report.foot_penetration_mm < 5.0,
                "IK foot penetration during Stage 1 approach on tick {}: {}mm",
                f.tick,
                f.ik_report.foot_penetration_mm
            );
            let init_pose = &f.poses[0];
            let init_vol = &f.volumes[0];
            let gp_mm = ground_penetration_mm(init_vol, 0.0);
            assert!(
                gp_mm < 5.0,
                "3D foot/body ground penetration during walk on tick {}: {gp_mm:.2}mm",
                f.tick
            );
            let l_foot_z = bone_tf(init_pose, SKEL_L_FOOT).position[2];
            let r_foot_z = bone_tf(init_pose, SKEL_R_FOOT).position[2];
            assert!(
                l_foot_z >= 0.0 && r_foot_z >= 0.0,
                "feet sank below ground during walk on tick {}: L={l_foot_z:.4}m R={r_foot_z:.4}m",
                f.tick
            );
            let root_q = init_pose.root.rotation;
            max_l_thigh_deg =
                max_l_thigh_deg.max(quat_angle_deg(root_q, bone_tf(init_pose, SKEL_L_THIGH).rotation));
            max_r_thigh_deg =
                max_r_thigh_deg.max(quat_angle_deg(root_q, bone_tf(init_pose, SKEL_R_THIGH).rotation));
            let l_knee_y = bone_tf(init_pose, SKEL_L_CALF).position[1];
            let r_knee_y = bone_tf(init_pose, SKEL_R_CALF).position[1];
            max_knee_split_y = max_knee_split_y.max((l_knee_y - r_knee_y).abs());
        }
        assert!(
            max_l_thigh_deg > 5.0 && max_r_thigh_deg > 5.0 && max_knee_split_y > 0.10,
            "expected non-zero opposite-phase Stage 1 leg swing: L={max_l_thigh_deg:.2}deg R={max_r_thigh_deg:.2}deg knee_split_y={max_knee_split_y:.3}m"
        );

        // Verify all frames across the entire simulation remain finite and pole-flip free.
        for f in &sim_walk.frames {
            assert!(!f.ik_report.pole_flip_detected);
            for pose in &f.poses {
                for (_, tf) in &pose.bones {
                    assert!(
                        tf.position.iter().all(|v| v.is_finite())
                            && tf.rotation.iter().all(|v| v.is_finite()),
                        "NaN/Inf bone transform on tick {}",
                        f.tick
                    );
                }
            }
        }

        // After arrival into Stage 2 (before Standing->Wall transition), legs settle cleanly back to rest.
        let first_play_idx = sim_walk
            .frames
            .iter()
            .position(|f| f.active_node == "approach_grab")
            .expect("expected transition from Stage 1 into approach_grab");
        let settled_play = &sim_walk.frames[first_play_idx + 16];
        assert_eq!(settled_play.poses[0].posture, PostureState::Standing);
        let rest_root_q = settled_play.poses[0].root.rotation;
        let settled_l_deg =
            quat_angle_deg(rest_root_q, bone_tf(&settled_play.poses[0], SKEL_L_THIGH).rotation);
        let settled_r_deg =
            quat_angle_deg(rest_root_q, bone_tf(&settled_play.poses[0], SKEL_R_THIGH).rotation);
        assert!(
            settled_l_deg < 1.0 && settled_r_deg < 1.0,
            "expected legs to settle cleanly to rest after Stage 1 arrival: L={settled_l_deg:.2}deg R={settled_r_deg:.2}deg"
        );
    }

    #[test]
    fn studio_sim_honors_contact_profiles_and_node_contact_rules() {
        let dir = std::env::temp_dir().join("backlot_studio_contact_rules_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join("manifest.toml");
        fs::write(
            &manifest_path,
            r#"
schema_version = 1
[pack]
id = "test.studio-contact"
name = "Studio Contact"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[contact_profiles.embrace]
rules = [
  { part_a = "pelvis", part_b = "pelvis", mode = "allow_overlap" },
  { part_a = "r_hand", part_b = "chest", mode = "surface_contact", max_depth_mm = 30.0 },
]

[[scenes]]
id = "studio_contact_demo"
display_name = "Studio Contact Demo"
entry_node = "hold"
[scenes.approach]
capture_radius_m = 0.25

[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "hold"
duration_sec = 0.6
contact_profile = "embrace"
contact_anchor = { source_role = "initiator", target_role = "target", kind = "pelvis_to_pelvis", offset_local = [0.0, -0.05, 0.0] }
contact_rules = [
  { part_a = "r_hand", part_b = "chest", mode = "forbid" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@studio"
  anim_clip = "hold_a"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "right_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "SKEL_Spine3"
  offset_local = [0.0, 0.0, 0.0]
  weight_curve = [[0.0, 1.0], [0.6, 1.0]]
"#,
        )
        .unwrap();

        let resp = handle_sim_api(
            &manifest_path,
            SimRequest {
                scene_id: "studio_contact_demo".into(),
                actor_a_cm: 180.0,
                actor_b_cm: 180.0,
                separation_m: 0.25,
                ..Default::default()
            },
        )
        .unwrap();

        let playing_frame = resp
            .frames
            .iter()
            .filter(|f| f.active_node == "hold")
            .find(|f| {
                f.penetrations
                    .iter()
                    .any(|p| p.part_a == "pelvis" && p.part_b == "pelvis")
            })
            .expect("expected Playing frame in hold node with pelvis<->pelvis contact");

        let pelvis_pen = playing_frame
            .penetrations
            .iter()
            .find(|p| p.part_a == "pelvis" && p.part_b == "pelvis")
            .unwrap();
        assert!(
            pelvis_pen.expected && !pelvis_pen.allowed_squish_mm.is_finite(),
            "Studio must mark AllowOverlap pelvis<->pelvis as expected with infinite squish budget: {pelvis_pen:?}"
        );
        // Verify node-local Forbid on (r_hand, chest) overrides the profile's SurfaceContact:
        assert!(
            playing_frame
                .penetrations
                .iter()
                .filter(|p| (p.part_a == "r_hand" && p.part_b == "chest")
                    || (p.part_a == "chest" && p.part_b == "r_hand"))
                .all(|p| !p.expected && p.allowed_squish_mm == 0.0),
            "node-local Forbid must override profile SurfaceContact in Studio: {:?}",
            playing_frame.penetrations
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_studio_expected_contacts_resolves_sockets_and_bone_to_bone() {
        let pack = parse_manifest_toml(
            r#"
schema_version = 1
[pack]
id = "test.studio-sockets"
name = "Studio Sockets"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.mouth_center]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.09, -0.04]
proxy_part = "head"

[sockets.pelvis_target]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.12, 0.0]
proxy_part = "pelvis"

[[scenes]]
id = "socket_scene"
display_name = "Socket Scene"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
contact_anchor = { source_role = "initiator", target_role = "target", kind = "bone_to_bone", source_bone = "mouth_center", target_bone = "pelvis_target" }
contact_rules = [
  { part_a = "head", part_b = "pelvis", mode = "allow_overlap" },
]
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@s"
  anim_clip = "c"
  bone_mask = "full"
  [[scenes.nodes.ik_pins]]
  source_role = "initiator"
  limb = "left_hand"
  target_kind = "role_bone"
  target_role = "target"
  target_bone = "pelvis_target"
  weight_curve = [[0.0, 1.0]]
"#,
        )
        .unwrap();

        let mut cmds = Vec::new();
        let manager = ManifestManager::new(std::slice::from_ref(&pack), &mut cmds);
        let snap = manager.current();
        let node = &pack.scenes[0].nodes[0];

        let init = EntityHandle::new(1, 1);
        let targ = EntityHandle::new(2, 1);
        let mut role_handles = BTreeMap::new();
        role_handles.insert("initiator".to_string(), init);
        role_handles.insert("target".to_string(), targ);

        let mut active_pins: ActiveActorIkMap = BTreeMap::new();
        active_pins
            .entry(init)
            .or_default()
            .insert(LimbSlot::LeftHand as u32, (LimbSlot::LeftHand, [0.0; 3], [0.0; 3], 1.0));

        let expected = build_studio_expected_contacts(
            Some(node),
            &snap,
            "test.studio-sockets",
            &[],
            AuditSceneProfile::Grapple,
            &["initiator".to_string(), "target".to_string()],
            &active_pins,
            &role_handles,
        );

        assert!(
            expected
                .iter()
                .any(|e| e.role_a == "initiator" && e.part_a == "l_hand" && e.role_b == "target" && e.part_b == "pelvis"),
            "socket-targeted IK pin must map to socket's proxy_part (`pelvis`): {expected:?}"
        );
        assert!(
            expected.iter().any(|e| {
                e.role_a == "initiator"
                    && e.part_a == "head"
                    && e.role_b == "target"
                    && e.part_b == "pelvis"
                    && e.allow_overlap
            }),
            "BoneToBone + AllowOverlap must produce allow_overlap ExpectedContact(head <-> pelvis): {expected:?}"
        );
    }

    #[test]
    fn post_api_sim_accepts_phase_warp_and_spring_bone_scale() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_studio_phase_warp_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let manifest_path = dir.join("manifest.toml");
        fs::write(
            &manifest_path,
            r#"
schema_version = 1
[pack]
id = "test.studio-phase-warp"
name = "Studio Phase Warp"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[[scenes]]
id = "warp_scene"
display_name = "Warp Scene"
entry_node = "hold"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "hold"
duration_sec = 0.5
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "t@s"
  anim_clip = "c"
  bone_mask = "full"
"#,
        )
        .unwrap();

        let (status, content_type, body) = dispatch_http_request(
            "POST",
            "/api/sim",
            br#"{"scene_id":"warp_scene","phase_warp":"snap_apex","spring_bone_scale":1.25}"#,
            &manifest_path,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(status, "200 OK");
        assert_eq!(content_type, "application/json");
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(parsed["frames"].as_array().is_some_and(|f| !f.is_empty()));
        assert!(parsed["frames"][0]["corridor_telemetry"].is_object());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_devtools_ipc_proxy_routes_roundtrip() {
        use backlot_bridge::ipc::{
            LiveCorridorTelemetryEntry, LiveLayerTraceEntry, LiveLeaseEntry,
        };
        use backlot_bridge::{decode_ipc_line, encode_ipc_line};

        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        // Verify offline / invalid-request behavior of all 4 routes (works even in restricted sandboxes).
        let (st_bad_jump, _, _) =
            dispatch_http_request("POST", "/api/live-jump", b"{bad", &pack, 1);
        assert_eq!(st_bad_jump, "400 Bad Request");
        let (st_bad_reload, _, _) =
            dispatch_http_request("POST", "/api/live-reload", b"{bad", &pack, 1);
        assert_eq!(st_bad_reload, "400 Bad Request");

        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(e) => panic!("unexpected bind error: {e}"),
        };
        let port = listener.local_addr().unwrap().port();
        // Probe whether loopback connect is permitted in the current sandbox before spawning server.
        match TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(100),
        ) {
            Ok(probe) => {
                drop(probe);
                let (s, _) = listener.accept().unwrap();
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(e) => panic!("unexpected probe connect error: {e}"),
        }
        let handle = std::thread::spawn(move || {
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: StudioIpcRequest = decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetLiveTelemetry => {
                        StudioIpcResponse::LiveTelemetry(LiveTelemetryPayload {
                            tick: 77,
                            sim_time_sec: 1.25,
                            corridors: vec![LiveCorridorTelemetryEntry {
                                scene_id: 42,
                                corridor_id: "mouth".into(),
                                depth_m: 0.12,
                                normalized_depth: 0.6,
                                radial_offset_m: [0.0, 0.01],
                                radial_strain: 0.2,
                                axial_velocity_mps: 0.3,
                                entry_contact: true,
                            }],
                            leases: vec![LiveLeaseEntry {
                                scene_id: 42,
                                actor_raw: 11,
                                actor_gen: 2,
                                role: "initiator".into(),
                                lease_state: "active".into(),
                                current_node: "hold".into(),
                            }],
                            layer_traces: vec![LiveLayerTraceEntry {
                                actor_raw: 11,
                                actor_gen: 2,
                                pack_id: "demo.pack".into(),
                                layer_id: "layer_a".into(),
                                slot: "top".into(),
                                priority: 5,
                                matched: true,
                                selected: true,
                                reason: "matched".into(),
                            }],
                        })
                    }
                    StudioIpcRequest::GetBootSelfTest => {
                        StudioIpcResponse::BootSelfTest(LiveBootSelfTestSummary {
                            passed: true,
                            total_checks: 3,
                            failed_checks: 0,
                            details: vec!["corridor:ok".into()],
                        })
                    }
                    StudioIpcRequest::JumpToNode {
                        scene_id,
                        node_id,
                        match_mode,
                    } => StudioIpcResponse::ActionAck {
                        ok: true,
                        message: format!("jumped {scene_id} -> {node_id} (mode={match_mode})"),
                    },
                    StudioIpcRequest::HotReloadPacks => StudioIpcResponse::ActionAck {
                        ok: true,
                        message: "reloaded 1 pack".into(),
                    },
                    StudioIpcRequest::SetGarmentState {
                        actor_raw,
                        slot,
                        state,
                    } => StudioIpcResponse::ActionAck {
                        ok: true,
                        message: format!("garment {actor_raw}:{slot}->{state}"),
                    },
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected: {other:?}"),
                    },
                };
                let bytes = encode_ipc_line(&resp).unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });

        let (st_tel, _, body_tel) =
            dispatch_http_request("GET", "/api/live-telemetry", b"", &pack, port);
        assert_eq!(st_tel, "200 OK");
        let tel_json: serde_json::Value = serde_json::from_slice(&body_tel).unwrap();
        assert_eq!(tel_json["connected"], true);
        assert_eq!(tel_json["telemetry"]["tick"], 77);
        assert_eq!(tel_json["telemetry"]["corridors"][0]["corridor_id"], "mouth");
        assert_eq!(tel_json["telemetry"]["leases"][0]["lease_state"], "active");
        assert_eq!(tel_json["telemetry"]["layer_traces"][0]["layer_id"], "layer_a");

        let (st_self, _, body_self) =
            dispatch_http_request("GET", "/api/live-selftest", b"", &pack, port);
        assert_eq!(st_self, "200 OK");
        let self_json: serde_json::Value = serde_json::from_slice(&body_self).unwrap();
        assert_eq!(self_json["connected"], true);
        assert_eq!(self_json["selftest"]["passed"], true);
        assert_eq!(self_json["selftest"]["total_checks"], 3);

        let (st_jump, _, body_jump) = dispatch_http_request(
            "POST",
            "/api/live-jump",
            br#"{"scene_id":42,"node_id":"climax","match_mode":1}"#,
            &pack,
            port,
        );
        assert_eq!(st_jump, "200 OK");
        let jump_json: serde_json::Value = serde_json::from_slice(&body_jump).unwrap();
        assert_eq!(jump_json["ok"], true);
        assert!(jump_json["message"].as_str().unwrap().contains("climax"));

        let (st_rel, _, body_rel) =
            dispatch_http_request("POST", "/api/live-reload", b"", &pack, port);
        assert_eq!(st_rel, "200 OK");
        let rel_json: serde_json::Value = serde_json::from_slice(&body_rel).unwrap();
        assert_eq!(rel_json["ok"], true);
        assert!(rel_json["message"].as_str().unwrap().contains("reloaded"));

        let (st_garm, _, body_garm) = dispatch_http_request(
            "POST",
            "/api/live-garment",
            br#"{"actor_raw":11,"slot":3,"state":1}"#,
            &pack,
            port,
        );
        assert_eq!(st_garm, "200 OK");
        let garm_json: serde_json::Value = serde_json::from_slice(&body_garm).unwrap();
        assert_eq!(garm_json["ok"], true);
        assert!(garm_json["message"].as_str().unwrap().contains("11:3->1"));

        handle.join().unwrap();
    }

    #[test]
    fn live_profiler_logs_and_streaming_http_routes_roundtrip_ipc() {
        use backlot_bridge::ipc::LiveStreamDictEntry;
        use backlot_bridge::{decode_ipc_line, encode_ipc_line};

        let pack = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../templates/sample-anim-pack/manifest.toml");

        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(e) => panic!("unexpected bind error: {e}"),
        };
        let port = listener.local_addr().unwrap().port();
        match TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(100),
        ) {
            Ok(probe) => {
                drop(probe);
                let (s, _) = listener.accept().unwrap();
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return,
            Err(e) => panic!("unexpected probe connect error: {e}"),
        }

        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let req: StudioIpcRequest = decode_ipc_line(&line).unwrap();
                let resp = match req {
                    StudioIpcRequest::GetPerfSummary => {
                        StudioIpcResponse::PerfSummary(LivePerfSummary {
                            tick: 240,
                            sample_count: 240,
                            estimated_fps: 59.8,
                            budget_percent: 42.5,
                            present_count: 100,
                            gpu_draws_completed: 99,
                            viewport_w: 2560,
                            viewport_h: 1440,
                            ..LivePerfSummary::default()
                        })
                    }
                    StudioIpcRequest::GetProfilerStats => StudioIpcResponse::ProfilerStats {
                        entries: vec![LivePluginProfileEntry {
                            plugin_id: "acme.demo".into(),
                            plugin_id_hash: 99,
                            call_count: 120,
                            avg_us: 12.0,
                            ema_us: 14.5,
                            max_us: 40,
                            error_count: 0,
                            disabled_hooks: 0,
                            last_error: None,
                        }],
                    },
                    StudioIpcRequest::GetLiveLogs {
                        after_seq,
                        min_level,
                        limit,
                    } => {
                        assert_eq!(after_seq, 10);
                        assert_eq!(min_level.as_deref(), Some("WARN"));
                        assert_eq!(limit, 25);
                        StudioIpcResponse::LiveLogs {
                            entries: vec![LiveLogEntry {
                                seq: 11,
                                ts_ms: 5500,
                                level: "WARN".into(),
                                target: "runtime".into(),
                                msg: "hot-reload queued".into(),
                            }],
                            latest_seq: 11,
                        }
                    }
                    StudioIpcRequest::GetStreamingStats => {
                        StudioIpcResponse::StreamingStats(LiveStreamingSnapshot {
                            tick: 240,
                            tracked_dict_count: 2,
                            resident_dict_count: 1,
                            loaded_bclip_count: 4,
                            vfs_mount_count: 3,
                            vfs_patched_doc_count: 1,
                            pool_bump_count: 2,
                            quarantined_pack_ids: vec!["bad.pack".into()],
                            dicts: vec![LiveStreamDictEntry {
                                dict_hash_hex: "0xdeadbeef".into(),
                                refcount: 2,
                                active_scene_pinned: true,
                                resident_in_snapshot: true,
                            }],
                        })
                    }
                    other => StudioIpcResponse::Error {
                        message: format!("unexpected: {other:?}"),
                    },
                };
                let bytes = encode_ipc_line(&resp).unwrap();
                stream.write_all(&bytes).unwrap();
            }
        });

        let (st_prof, _, body_prof) =
            dispatch_http_request("GET", "/api/live-profiler", b"", &pack, port);
        assert_eq!(st_prof, "200 OK");
        let prof_json: serde_json::Value = serde_json::from_slice(&body_prof).unwrap();
        assert_eq!(prof_json["connected"], true);
        assert_eq!(prof_json["summary"]["tick"], 240);
        assert_eq!(prof_json["plugins"][0]["plugin_id"], "acme.demo");

        let (st_logs, _, body_logs) = dispatch_http_request(
            "GET",
            "/api/live-logs?after_seq=10&level=WARN&limit=25",
            b"",
            &pack,
            port,
        );
        assert_eq!(st_logs, "200 OK");
        let logs_json: serde_json::Value = serde_json::from_slice(&body_logs).unwrap();
        assert_eq!(logs_json["connected"], true);
        assert_eq!(logs_json["latest_seq"], 11);
        assert_eq!(logs_json["entries"][0]["level"], "WARN");

        let (st_str, _, body_str) =
            dispatch_http_request("GET", "/api/live-streaming", b"", &pack, port);
        assert_eq!(st_str, "200 OK");
        let str_json: serde_json::Value = serde_json::from_slice(&body_str).unwrap();
        assert_eq!(str_json["connected"], true);
        assert_eq!(str_json["streaming"]["vfs_mount_count"], 3);
        assert_eq!(str_json["streaming"]["dicts"][0]["dict_hash_hex"], "0xdeadbeef");

        handle.join().unwrap();
    }

    #[test]
    fn studio_phase_f_directional_volumes_refit_foot_lock_corridor_and_export() {
        // 1. Directional asymmetric body volumes + GarmentRefitMode scaling (Compressed < Natural < RigidArmor).
        let asym = BodyMetricsMmSpec {
            chest_anterior_mm: Some(215),
            chest_posterior_mm: Some(95),
            belly_anterior_mm: Some(150),
            belly_posterior_mm: Some(90),
            pelvis_anterior_mm: Some(110),
            pelvis_posterior_mm: Some(175),
            ..Default::default()
        };
        let ik_nat = handle_ik_api(IkRequest {
            actor_a_cm: 175.0,
            actor_b_cm: 175.0,
            actor_a_build: BodyBuild::Average,
            actor_b_build: BodyBuild::Average,
            actor_a_refit_mode: GarmentRefitMode::Natural,
            actor_a_directional_mm: Some(asym),
            separation_m: 0.65,
            max_knee_flex_deg: 48.0,
            allow_pelvis_compensation: true,
            ..Default::default()
        });
        let ik_comp = handle_ik_api(IkRequest {
            actor_a_cm: 175.0,
            actor_b_cm: 175.0,
            actor_a_build: BodyBuild::Average,
            actor_b_build: BodyBuild::Average,
            actor_a_refit_mode: GarmentRefitMode::Compressed,
            actor_a_directional_mm: Some(asym),
            separation_m: 0.65,
            max_knee_flex_deg: 48.0,
            allow_pelvis_compensation: true,
            ..Default::default()
        });
        let ik_armor = handle_ik_api(IkRequest {
            actor_a_cm: 175.0,
            actor_b_cm: 175.0,
            actor_a_build: BodyBuild::Average,
            actor_b_build: BodyBuild::Average,
            actor_a_refit_mode: GarmentRefitMode::RigidArmor,
            actor_a_directional_mm: Some(asym),
            separation_m: 0.65,
            max_knee_flex_deg: 48.0,
            allow_pelvis_compensation: true,
            ..Default::default()
        });
        assert_eq!(ik_nat.directional_a.chest_anterior_mm, 215);
        assert_eq!(ik_nat.directional_a.chest_posterior_mm, 95);
        assert_eq!(ik_nat.directional_a.pelvis_posterior_mm, 175);
        assert!(
            ik_comp.volumes[0].chest.radii[1] < ik_nat.volumes[0].chest.radii[1],
            "Compressed chest depth ({}) must be smaller than Natural ({})",
            ik_comp.volumes[0].chest.radii[1],
            ik_nat.volumes[0].chest.radii[1]
        );
        assert!(
            ik_armor.volumes[0].chest.radii[1] > ik_nat.volumes[0].chest.radii[1],
            "RigidArmor chest depth ({}) must exceed Natural ({})",
            ik_armor.volumes[0].chest.radii[1],
            ik_nat.volumes[0].chest.radii[1]
        );

        // 2. Corridor spline & depth-waypoints 3D overlay + auto foot_lock timeline curve.
        let tmp = std::env::temp_dir().join(format!(
            "backlot_studio_phase_f_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("clips")).unwrap();
        let manifest_path = tmp.join("manifest.toml");
        let manifest_toml = r#"
schema_version = 1

[pack]
id = "acme.corridor-demo"
name = "Corridor Demo"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT", "SKEL_Pelvis", "SKEL_Spine3"]

[sockets.sleeve_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.08, 0.02]
rotation_deg = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.04
min_depth_m = 0.0
max_depth_m = 0.22
hold_aim_angle_deg = 30.0

[sockets.sleeve_entry.biomechanics]
firmness = 0.55
friction = 0.35
responsiveness = 0.70

[[sockets.sleeve_entry.depth_waypoints]]
depth_m = 0.0
offset_local = [0.0, 0.0, 0.0]
radius_m = 0.04

[[sockets.sleeve_entry.depth_waypoints]]
depth_m = 0.11
offset_local = [0.0, 0.0, 0.025]
radius_m = 0.036

[[sockets.sleeve_entry.depth_waypoints]]
depth_m = 0.22
offset_local = [0.0, 0.0, 0.04]
radius_m = 0.032

[[scenes]]
id = "corridor_scene"
display_name = "Corridor Scene"
entry_node = "engage"

[[scenes.roles]]
slot = "initiator"

[[scenes.roles]]
slot = "target"

[[scenes.nodes]]
id = "engage"
duration_sec = 1.2
posture_in = "standing"
posture_out = "standing"

[scenes.nodes.contact_anchor]
source_role = "initiator"
target_role = "target"
kind = "corridor_align"
source_bone = "SKEL_R_Hand"
target_bone = "socket:sleeve_entry"
max_cone_deg = 18.0
min_depth_m = 0.0
max_depth_m = 0.22

[[scenes.nodes.clips]]
role = "initiator"
anim_dict = "acme@demo"
anim_clip = "idle_a"
bone_mask = "full"

[[scenes.nodes.clips]]
role = "target"
anim_dict = "acme@demo"
anim_clip = "idle_b"
bone_mask = "full"
"#;
        fs::write(&manifest_path, manifest_toml).unwrap();

        let sim = handle_sim_api(
            &manifest_path,
            SimRequest {
                scene_id: "corridor_scene".into(),
                actor_a_cm: 180.0,
                actor_b_cm: 172.0,
                separation_m: 0.50,
                ..Default::default()
            },
        )
        .unwrap();

        let engage_frame = sim
            .frames
            .iter()
            .find(|f| f.active_node == "engage")
            .expect("engage playing frame");
        assert_eq!(engage_frame.corridor_overlays.len(), 1);
        let ov = &engage_frame.corridor_overlays[0];
        assert_eq!(ov.socket, "socket:sleeve_entry");
        assert_eq!(ov.spline_points.len(), 13);
        assert_eq!(ov.waypoints.len(), 3);
        assert!(ov.hold_aim_angle_deg > ov.aim_angle_deg);

        // Standing posture frames should register non-zero foot locks (planted feet).
        assert!(
            sim.frames
                .iter()
                .any(|f| f.foot_lock_l > 0.5 && f.foot_lock_r > 0.5),
            "expected planted standing feet to lock in foot_lock timeline"
        );

        // 3. 1-Click Export body_profile.toml HTTP route returns lint-clean TOML.
        let body = serde_json::to_vec(&serde_json::json!({
            "height_cm": 176.0,
            "build": "muscular",
            "refit_mode": "compressed",
            "directional_mm": {
                "chest_anterior_mm": 185,
                "chest_posterior_mm": 95,
                "pelvis_posterior_mm": 165
            },
            "body_id": "acme.studio-exported",
            "name": "Studio Exported Body"
        }))
        .unwrap();
        let (status, _, resp_bytes) = dispatch_http_request(
            "POST",
            "/api/export-body-profile",
            &body,
            &manifest_path,
            DEFAULT_STUDIO_IPC_PORT,
        );
        assert_eq!(status, "200 OK");
        let export_json: serde_json::Value = serde_json::from_slice(&resp_bytes).unwrap();
        assert_eq!(export_json["ok"], true);
        assert_eq!(export_json["body_id"], "acme.studio-exported");
        let toml_text = export_json["toml"].as_str().unwrap();
        let parsed = backlot_stage::parse_body_profile_toml(toml_text).unwrap();
        assert_eq!(parsed.metrics_mm.chest_anterior_mm, Some(185));
        assert_eq!(parsed.metrics_mm.pelvis_posterior_mm, Some(165));
        assert_eq!(parsed.garment_refit.default_mode, GarmentRefitMode::Compressed);
        let lint = crate::calibrate_cli::lint_body_profile_spec(&parsed);
        assert!(lint.is_empty(), "exported body_profile must lint clean: {lint:?}");

        let _ = fs::remove_dir_all(&tmp);
    }
}
