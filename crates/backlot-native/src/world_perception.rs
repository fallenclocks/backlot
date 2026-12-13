//! RAGE 8 `WorldPerceptionProvider` adapter (`Rage8WorldPerceptionScanner`).
//!
//! Engine-agnostic two-tier live world perception (see `docs-internal/adr/ARCHITECTURE_V2_ALGORITHMS.md` §6):
//!
//! * **Fast per-tick tier (60 Hz):** up to 5 downward ground rays
//!   ([`WorldProbeMask::GROUND_DEFAULT`]) per active scene actor — pelvis, `SKEL_L_Foot`,
//!   `SKEL_R_Foot`, `SKEL_L_Calf` (left knee) and `SKEL_R_Calf` (right knee) — resolved into
//!   [`ActorTerrainPerception`] (`ground_z`, `normal`, `clearance_m`, `slope_deg`, `avg_normal`).
//! * **Throttled spatial tier (every 6 ticks ≈ 10 Hz, or when any scene actor moved > 0.15 m):**
//!   8-azimuth horizontal swept spheres (`r = 0.25 m`, `range = 2.0 m`), nearby entity AABBs
//!   (vehicles, non-scene peds, hit entities with measured model half-extents), ledge / bench /
//!   counter / wall / vehicle [`PerceivedAffordance`]s and [`PerceivedActorDimensions`].
//!
//! The scanner never touches engine memory itself: every query goes through the
//! [`WorldProbeBackend`] trait (or [`GameBridge::probe_world_batch`] via
//! [`Rage8WorldPerceptionScanner::sample_with_bridge`]), so it contains zero hardcoded RVAs and no
//! third-party hook dependencies.
//!
//! # Allocation behaviour
//! All scratch buffers (probe requests, probe results, raw obstacles, cached bones / vehicles /
//! peds, obstacle & affordance caches) are pre-reserved in [`Rage8WorldPerceptionScanner::new`] and
//! reused in place, so the scanner itself performs no heap allocation in steady state. The only
//! per-tick heap use is `PerceivedAffordance::kind` (an owned `String` in the shared bridge type),
//! cloned for each cached affordance, and whatever the backend allocates internally (the default
//! `GameBridge::probe_world_batch` returns a `Vec`).

use backlot_bridge::{
    bones::{SKEL_L_CALF, SKEL_L_FOOT, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT},
    ActorSnapshot, ActorTerrainPerception, EntityHandle, GameBridge, ObstacleKind, ObstacleScanEvidence,
    PerceivedActorDimensions, PerceivedAffordance, ProbeEntityKind, TerrainContactSample, TickId,
    TransformPod, WearableFlags, WorldObstacle, WorldPerceptionProvider, WorldPerceptionSnapshot,
    WorldProbeCounts, WorldProbeHit, WorldProbeMask, WorldProbeRequest, WorldProbeShape, WorldSnapshot,
};
use glam::{Quat, Vec2, Vec3};

/// Maximum number of active scene actors sampled per tick.
pub const MAX_SCENE_ACTORS: usize = 4;
/// Ground rays per actor: `[pelvis, left_foot, right_foot, left_knee, right_knee]`.
pub const TERRAIN_RAYS_PER_ACTOR: usize = 5;
/// Number of horizontal swept-sphere azimuths per actor.
pub const SCAN_AZIMUTHS: usize = 8;
/// Horizontal swept-sphere radius (m).
pub const SCAN_RADIUS_M: f32 = 0.25;
/// Horizontal swept-sphere range (m).
pub const SCAN_RANGE_M: f32 = 2.0;
/// Spatial scan period in ticks (`60 Hz / 6 = 10 Hz`).
pub const SCAN_PERIOD_TICKS: u64 = 6;
/// Actor displacement (m) since the last spatial scan that forces an immediate rescan.
pub const SCAN_MOVE_TRIGGER_M: f32 = 0.15;
/// Radius (m) around scene actors in which vehicles / peds are extracted as obstacles.
pub const NEARBY_ENTITY_RADIUS_M: f32 = 5.0;
/// Hard cap on perceived obstacles per snapshot.
pub const MAX_OBSTACLES: usize = 32;
/// Hard cap on perceived affordances per snapshot.
pub const MAX_AFFORDANCES: usize = 16;

/// Surfaces whose normal `z` is at least this (`cos 45°`) are walkable ground, not obstacles.
const WALKABLE_NORMAL_Z: f32 = std::f32::consts::FRAC_1_SQRT_2;
const PELVIS_RAY_UP_M: f32 = 0.3;
const PELVIS_RAY_DOWN_M: f32 = 2.0;
const LIMB_RAY_UP_M: f32 = 0.5;
const LIMB_RAY_DOWN_M: f32 = 1.2;
/// Assumed obstacle thickness behind a swept-sphere contact when no measured extents exist.
const ESTIMATED_THICKNESS_M: f32 = 0.30;
/// Height assumed for obstacles whose top surface could not be found (walls, pillars).
const TALL_OBSTACLE_M: f32 = 2.2;
const MAX_RAW_OBSTACLES: usize = 16;
const TOP_PROBES_PER_OBSTACLE: usize = 4;
const TOP_PROBE_INWARD_M: [f32; TOP_PROBES_PER_OBSTACLE] = [0.12, 0.45, 0.80, 1.15];
const MAX_PROBE_REQUESTS: usize = MAX_SCENE_ACTORS * SCAN_AZIMUTHS
    + MAX_RAW_OBSTACLES * TOP_PROBES_PER_OBSTACLE
    + MAX_SCENE_ACTORS * TERRAIN_RAYS_PER_ACTOR;
const SEAT_MIN_HEIGHT_M: f32 = 0.30;
const LEDGE_MIN_HEIGHT_M: f32 = 0.65;
const WALL_MIN_HEIGHT_M: f32 = 1.30;
const FALLBACK_PELVIS_HEIGHT_M: f32 = 0.95;

fn mm(v: u16) -> f32 {
    f32::from(v) / 1000.0
}

fn sanitize_up_normal(raw: [f32; 3]) -> Vec3 {
    let v = Vec3::from_array(raw);
    if v.is_finite() && v.length_squared() > 1e-8 {
        let n = v.normalize();
        if n.z < 0.0 {
            -n
        } else {
            n
        }
    } else {
        Vec3::Z
    }
}

/// Batched probe interface consumed by the scanner.
///
/// `results.len() == requests.len()`. A missing hit alone cannot establish a miss.
pub trait WorldProbeBackend {
    fn probe_batch(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
    );

    /// Add one outcome per request. Older backends supply best-effort geometry only.
    fn probe_batch_with_counts(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        self.probe_batch(requests, results);
        counts.unknown += requests.len();
    }

    /// Measured model half-extents (`GET_MODEL_DIMENSIONS`) of a hit entity, when available.
    fn entity_half_extents(&mut self, _entity: EntityHandle) -> Option<[f32; 3]> {
        None
    }
}

/// Backend that never hits anything (default for a freshly constructed scanner).
#[derive(Debug, Clone, Copy, Default)]
pub struct NullProbeBackend;

impl WorldProbeBackend for NullProbeBackend {
    fn probe_batch(
        &mut self,
        _requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
    ) {
        results.fill(None);
    }

    fn probe_batch_with_counts(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        results.fill(None);
        counts.unsupported += requests.len();
    }
}

/// Adapter routing scanner probes through [`GameBridge::probe_world_batch`].
#[derive(Debug)]
pub struct BridgeProbeBackend<'a, B: GameBridge + ?Sized> {
    bridge: &'a B,
}

impl<'a, B: GameBridge + ?Sized> BridgeProbeBackend<'a, B> {
    pub fn new(bridge: &'a B) -> Self {
        Self { bridge }
    }
}

impl<B: GameBridge + ?Sized> WorldProbeBackend for BridgeProbeBackend<'_, B> {
    fn probe_batch(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
    ) {
        self.bridge.probe_world_batch_into(requests, results, &mut WorldProbeCounts::default());
    }

    fn probe_batch_with_counts(
        &mut self,
        requests: &[WorldProbeRequest],
        results: &mut [Option<WorldProbeHit>],
        counts: &mut WorldProbeCounts,
    ) {
        self.bridge.probe_world_batch_into(requests, results, counts);
    }
}

#[derive(Debug, Clone, Copy)]
struct CachedVehicle {
    handle: EntityHandle,
    center: Vec3,
    rot: Quat,
    half: Vec3,
}

#[derive(Debug, Clone, Copy)]
struct CachedPed {
    handle: EntityHandle,
    root: Vec3,
    height_m: f32,
}

#[derive(Debug, Clone, Copy)]
struct CachedAffordance {
    id: u64,
    kind: &'static str,
    edge_world: [f32; 3],
    normal: [f32; 3],
    height_above_ground_m: f32,
    free_depth_m: f32,
    span_m: f32,
    parent_entity: Option<EntityHandle>,
}

#[derive(Debug, Clone, Copy)]
struct SceneCtx {
    handle: EntityHandle,
    sweep_origin: Vec3,
    ground_ref: f32,
}

/// Accumulated swept-sphere contacts belonging to one physical object.
#[derive(Debug, Clone, Copy)]
struct RawObstacle {
    entity: Option<EntityHandle>,
    kind: ProbeEntityKind,
    transform: Option<TransformPod>,
    normal_sum: Vec3,
    min_xy: Vec2,
    max_xy: Vec2,
    nearest_dist: f32,
    nearest_pt: Vec3,
    ctx: usize,
    probe_base: usize,
    top_z: Option<f32>,
    depth_m: f32,
}

impl RawObstacle {
    fn normal_dir(&self) -> Vec3 {
        let n = Vec3::new(self.normal_sum.x, self.normal_sum.y, 0.0);
        if n.length_squared() > 1e-8 {
            n.normalize()
        } else {
            Vec3::X
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ScanAnchor {
    handle: EntityHandle,
    root: Vec3,
}

/// Internal scratch + cache state (split from the probe backend for disjoint borrows).
#[derive(Debug)]
struct ScanState {
    bones: Vec<(u16, TransformPod)>,
    vehicles: Vec<CachedVehicle>,
    peds: Vec<CachedPed>,
    requests: Vec<WorldProbeRequest>,
    req_len: usize,
    results: Vec<Option<WorldProbeHit>>,
    raws: Vec<RawObstacle>,
    ctxs: Vec<SceneCtx>,
    obstacles: Vec<WorldObstacle>,
    affordances: Vec<CachedAffordance>,
    anchors: Vec<ScanAnchor>,
    contacts: [[Vec3; TERRAIN_RAYS_PER_ACTOR]; MAX_SCENE_ACTORS],
    ignore: Vec<EntityHandle>,
    has_scanned: bool,
    last_sample_tick: TickId,
    last_scan_tick: TickId,
    spatial_probes: WorldProbeCounts,
    truncated: bool,
    scan_count: u64,
}

/// RAGE 8 world perception scanner (zero hardcoded RVAs, no hook-library dependency).
#[derive(Debug)]
pub struct Rage8WorldPerceptionScanner<P = NullProbeBackend> {
    probe: P,
    state: ScanState,
}

impl Default for Rage8WorldPerceptionScanner<NullProbeBackend> {
    fn default() -> Self {
        Self::new()
    }
}

impl Rage8WorldPerceptionScanner<NullProbeBackend> {
    /// Scanner with a [`NullProbeBackend`]; use [`Self::sample_with_bridge`] /
    /// [`Self::sample_with_backend`] or [`Self::with_probe`] to give it a live world.
    pub fn new() -> Self {
        Self::with_probe(NullProbeBackend)
    }
}

impl<P> Rage8WorldPerceptionScanner<P> {
    /// Scanner owning `probe` (used by the [`WorldPerceptionProvider`] implementation).
    pub fn with_probe(probe: P) -> Self {
        Self {
            probe,
            state: ScanState::new(),
        }
    }

    pub fn probe_mut(&mut self) -> &mut P {
        &mut self.probe
    }

    /// Number of throttled spatial scans executed so far.
    pub fn spatial_scan_count(&self) -> u64 {
        self.state.scan_count
    }

    /// Force the next sample to run the throttled spatial tier.
    pub fn force_spatial_scan(&mut self) {
        self.state.has_scanned = false;
    }

    /// Cache bones, vehicle AABBs and ped positions from the host snapshot. Call once per tick
    /// before sampling (reuses buffers; no allocation after warm-up).
    pub fn observe_world(&mut self, snapshot: &WorldSnapshot) {
        self.state.observe_world(snapshot);
    }

    /// Capacities of all internal scratch buffers (steady-state regression probe).
    pub fn buffer_capacities(&self) -> [usize; 8] {
        let s = &self.state;
        [
            s.bones.capacity(),
            s.vehicles.capacity(),
            s.peds.capacity(),
            s.requests.capacity(),
            s.results.capacity(),
            s.raws.capacity(),
            s.obstacles.capacity(),
            s.affordances.capacity(),
        ]
    }

    /// Sample through an explicit backend.
    pub fn sample_with_backend<B: WorldProbeBackend + ?Sized>(
        &mut self,
        backend: &mut B,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        self.state.run(backend, tick, actors, out);
    }

    /// Sample through [`GameBridge::probe_world_batch`].
    pub fn sample_with_bridge<G: GameBridge + ?Sized>(
        &mut self,
        bridge: &G,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        let mut backend = BridgeProbeBackend::new(bridge);
        self.state.run(&mut backend, tick, actors, out);
    }
}

impl<P: WorldProbeBackend + Send> WorldPerceptionProvider for Rage8WorldPerceptionScanner<P> {
    fn sample_perception(
        &mut self,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        self.state.run(&mut self.probe, tick, actors, out);
    }
}

fn push_request(
    requests: &mut Vec<WorldProbeRequest>,
    len: &mut usize,
    start: Vec3,
    end: Vec3,
    shape: WorldProbeShape,
    mask: WorldProbeMask,
    ignore: &[EntityHandle],
) -> usize {
    let idx = *len;
    if idx < requests.len() {
        let slot = &mut requests[idx];
        slot.start = start.to_array();
        slot.end = end.to_array();
        slot.shape = shape;
        slot.mask = mask;
        slot.ignore.clear();
        slot.ignore.extend_from_slice(ignore);
    } else {
        requests.push(WorldProbeRequest {
            start: start.to_array(),
            end: end.to_array(),
            shape,
            mask,
            ignore: ignore.to_vec(),
        });
    }
    *len += 1;
    idx
}

fn run_batch<B: WorldProbeBackend + ?Sized>(
    probe: &mut B,
    requests: &[WorldProbeRequest],
    results: &mut Vec<Option<WorldProbeHit>>,
) {
    results.clear();
    results.resize(requests.len(), None);
    probe.probe_batch(requests, results);
}

fn actor_bones<'a>(actor: &ActorSnapshot, bones: &'a [(u16, TransformPod)]) -> &'a [(u16, TransformPod)] {
    let start = actor.bone_slice.0 as usize;
    let end = start.saturating_add(actor.bone_slice.1 as usize);
    bones.get(start..end).unwrap_or(&[])
}

/// `[pelvis, left_foot, right_foot, left_knee, right_knee]` world positions (live bones, with a
/// skeleton-metric fallback when a bone is missing).
fn contact_points(
    actor: &ActorSnapshot,
    bones: &[(u16, TransformPod)],
) -> [Vec3; TERRAIN_RAYS_PER_ACTOR] {
    let slice = actor_bones(actor, bones);
    let root = actor.root.position_vec3();
    let rot = actor.root.rotation_quat();
    let sk = &actor.skeleton;
    let pelvis_h = if sk.pelvis_height_mm > 0 {
        mm(sk.pelvis_height_mm)
    } else {
        FALLBACK_PELVIS_HEIGHT_M
    };
    let heel = mm(sk.heel_offset_mm);
    let lower = mm(sk.lower_leg_mm).max(0.1);
    let find = |id: u16, fallback: Vec3| -> Vec3 {
        slice
            .iter()
            .find_map(|(b, tf)| (*b == id).then(|| tf.position_vec3()))
            .filter(|p| p.is_finite())
            .unwrap_or(fallback)
    };
    let local = |x: f32, z: f32| root + rot * Vec3::new(x, 0.0, z);
    [
        find(SKEL_PELVIS, local(0.0, pelvis_h)),
        find(SKEL_L_FOOT, local(0.10, heel)),
        find(SKEL_R_FOOT, local(-0.10, heel)),
        find(SKEL_L_CALF, local(0.10, lower)),
        find(SKEL_R_CALF, local(-0.10, lower)),
    ]
}

fn terrain_sample(point: Vec3, hit: Option<&WorldProbeHit>) -> TerrainContactSample {
    match hit {
        Some(h) if Vec3::from_array(h.position).is_finite() => {
            let ground_z = h.position[2];
            TerrainContactSample {
                point_world: point.to_array(),
                ground_z,
                normal: sanitize_up_normal(h.normal).to_array(),
                clearance_m: point.z - ground_z,
                hit_entity: h.hit_entity,
                material_hash: h.material_hash,
                valid: true,
            }
        }
        _ => TerrainContactSample {
            point_world: point.to_array(),
            ..TerrainContactSample::default()
        },
    }
}

/// Perceived physical proportions from the live skeleton metrics and wearables.
pub fn perceive_actor_dimensions(actor: &ActorSnapshot) -> PerceivedActorDimensions {
    let sk = &actor.skeleton;
    // Anthropometric ratios: shoulder height ~ 0.818 H, eye/head-centre height ~ 0.936 H.
    let shoulder = if sk.shoulder_height_mm > 0 {
        mm(sk.shoulder_height_mm)
    } else {
        1.55 * if sk.pelvis_height_mm > 0 {
            mm(sk.pelvis_height_mm)
        } else {
            FALLBACK_PELVIS_HEIGHT_M
        }
    };
    let hat = if actor.wearables.contains(WearableFlags::HAT) {
        0.10
    } else {
        0.0
    };
    let base_height = shoulder / 0.818;
    let arm_len = if sk.arm_span_mm > sk.shoulder_width_mm && sk.shoulder_width_mm > 0 {
        0.5 * (mm(sk.arm_span_mm) - mm(sk.shoulder_width_mm))
    } else if sk.arm_span_mm > 0 {
        0.5 * mm(sk.arm_span_mm) - 0.10
    } else {
        0.36 * base_height
    };
    PerceivedActorDimensions {
        actor: actor.handle,
        standing_height_m: base_height + hat,
        shoulder_height_m: shoulder,
        head_height_m: 0.936 * base_height + hat,
        upper_leg_m: mm(sk.upper_leg_mm),
        lower_leg_m: mm(sk.lower_leg_mm),
        arm_len_m: arm_len.max(0.0),
        wearables: actor.wearables,
    }
}

fn fnv_mix(mut h: u64, v: u64) -> u64 {
    for b in v.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn affordance_id(kind: &str, entity: Option<EntityHandle>, edge: Vec3) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for b in kind.bytes() {
        h = fnv_mix(h, u64::from(b));
    }
    match entity {
        Some(e) => h = fnv_mix(h, (u64::from(e.raw) << 32) | u64::from(e.gen)),
        None => {
            // Quantize to 10 cm so jitter never changes the id of a static affordance.
            for c in edge.to_array() {
                h = fnv_mix(h, (c * 10.0).round() as i64 as u64);
            }
        }
    }
    h
}

/// Closest point on a rotated box to `p` and the outward face normal (world space).
fn obb_closest(center: Vec3, rot: Quat, half: Vec3, p: Vec3) -> (Vec3, Vec3) {
    let inv = rot.inverse();
    let local = inv * (p - center);
    let clamped = local.clamp(-half, half);
    let delta = local - clamped;
    let (closest_local, normal_local) = if delta.length_squared() > 1e-10 {
        let a = delta.abs();
        let axis = if a.x >= a.y && a.x >= a.z {
            0
        } else if a.y >= a.z {
            1
        } else {
            2
        };
        let mut n = Vec3::ZERO;
        n[axis] = delta[axis].signum();
        (clamped, n)
    } else {
        // Inside: push to the nearest face.
        let pen = half - local.abs();
        let axis = if pen.x <= pen.y && pen.x <= pen.z {
            0
        } else if pen.y <= pen.z {
            1
        } else {
            2
        };
        let mut c = local;
        let mut n = Vec3::ZERO;
        let s = if local[axis] >= 0.0 { 1.0 } else { -1.0 };
        c[axis] = s * half[axis];
        n[axis] = s;
        (c, n)
    };
    (center + rot * closest_local, rot * normal_local)
}

fn horizontal_unit(v: Vec3, fallback: Vec3) -> Vec3 {
    let h = Vec3::new(v.x, v.y, 0.0);
    if h.length_squared() > 1e-8 {
        h.normalize()
    } else {
        fallback
    }
}

impl ScanState {
    fn new() -> Self {
        Self {
            bones: Vec::with_capacity(512),
            vehicles: Vec::with_capacity(32),
            peds: Vec::with_capacity(64),
            requests: Vec::with_capacity(MAX_PROBE_REQUESTS),
            req_len: 0,
            results: Vec::with_capacity(MAX_PROBE_REQUESTS),
            raws: Vec::with_capacity(MAX_RAW_OBSTACLES),
            ctxs: Vec::with_capacity(MAX_SCENE_ACTORS),
            obstacles: Vec::with_capacity(MAX_OBSTACLES),
            affordances: Vec::with_capacity(MAX_AFFORDANCES),
            anchors: Vec::with_capacity(MAX_SCENE_ACTORS),
            contacts: [[Vec3::ZERO; TERRAIN_RAYS_PER_ACTOR]; MAX_SCENE_ACTORS],
            ignore: Vec::with_capacity(2 * MAX_SCENE_ACTORS),
            has_scanned: false,
            last_sample_tick: 0,
            last_scan_tick: 0,
            spatial_probes: WorldProbeCounts::default(),
            truncated: false,
            scan_count: 0,
        }
    }

    fn observe_world(&mut self, snapshot: &WorldSnapshot) {
        self.bones.clear();
        self.bones.extend_from_slice(&snapshot.bones);
        self.vehicles.clear();
        for v in &snapshot.vehicles {
            let mut half = Vec3::from_array(v.bounds_half_extents).abs();
            if !half.is_finite() || half.max_element() < 0.05 {
                half = Vec3::new(1.0, 2.2, 0.8);
            }
            let center = v.root.position_vec3();
            if center.is_finite() {
                self.vehicles.push(CachedVehicle {
                    handle: v.handle,
                    center,
                    rot: v.root.rotation_quat(),
                    half,
                });
            }
        }
        self.peds.clear();
        for a in &snapshot.actors {
            let root = a.root.position_vec3();
            if root.is_finite() {
                self.peds.push(CachedPed {
                    handle: a.handle,
                    root,
                    height_m: perceive_actor_dimensions(a).standing_height_m,
                });
            }
        }
    }

    fn run<B: WorldProbeBackend + ?Sized>(
        &mut self,
        probe: &mut B,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        // A rollback can land exactly on the old scan tick. Never reuse a
        // previous timeline's boxes, even when there are no actors to rescan.
        if tick < self.last_sample_tick {
            self.has_scanned = false;
            self.obstacles.clear();
            self.affordances.clear();
        }
        self.last_sample_tick = tick;
        let actors_truncated = actors.len() > MAX_SCENE_ACTORS;
        let actors = &actors[..actors.len().min(MAX_SCENE_ACTORS)];
        out.tick = tick;
        out.actor_terrain.clear();
        out.obstacles.clear();
        out.affordances.clear();
        out.actor_dimensions.clear();

        self.terrain_pass(probe, actors, out);
        if self.needs_spatial_scan(tick, actors) {
            self.spatial_probes = WorldProbeCounts::default();
            self.truncated = actors_truncated;
            self.spatial_scan(probe, tick, actors, out);
        }

        // Spatial scans require at least one actor and submit SCAN_AZIMUTHS sweeps
        // per actor. A cached result keeps its original attempt tick.
        out.obstacle_scan_tick = self.has_scanned.then_some(self.last_scan_tick);
        out.obstacle_scan_evidence = if self.has_scanned {
            ObstacleScanEvidence::Spatial {
                probes: self.spatial_probes,
                truncated: self.truncated,
            }
        } else {
            ObstacleScanEvidence::Unknown
        };
        out.obstacles.extend_from_slice(&self.obstacles);
        for a in &self.affordances {
            out.affordances.push(PerceivedAffordance {
                id: a.id,
                kind: a.kind.to_string(),
                edge_world: a.edge_world,
                normal: a.normal,
                height_above_ground_m: a.height_above_ground_m,
                free_depth_m: a.free_depth_m,
                span_m: a.span_m,
                parent_entity: a.parent_entity,
            });
        }
        for actor in actors {
            out.actor_dimensions.push(perceive_actor_dimensions(actor));
        }
    }

    // ---------------------------------------------------------------- fast tier

    fn terrain_pass<B: WorldProbeBackend + ?Sized>(
        &mut self,
        probe: &mut B,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        self.req_len = 0;
        for (i, actor) in actors.iter().enumerate() {
            self.contacts[i] = contact_points(actor, &self.bones);
            for (k, p) in self.contacts[i].iter().enumerate() {
                let (up, down) = if k == 0 {
                    (PELVIS_RAY_UP_M, PELVIS_RAY_DOWN_M)
                } else {
                    (LIMB_RAY_UP_M, LIMB_RAY_DOWN_M)
                };
                push_request(
                    &mut self.requests,
                    &mut self.req_len,
                    Vec3::new(p.x, p.y, p.z + up),
                    Vec3::new(p.x, p.y, p.z - down),
                    WorldProbeShape::Ray,
                    WorldProbeMask::GROUND_DEFAULT,
                    &[],
                );
            }
        }
        run_batch(probe, &self.requests[..self.req_len], &mut self.results);

        for (i, actor) in actors.iter().enumerate() {
            let base = i * TERRAIN_RAYS_PER_ACTOR;
            let sample = |k: usize| {
                terrain_sample(self.contacts[i][k], self.results[base + k].as_ref())
            };
            let mut t = ActorTerrainPerception {
                actor: actor.handle,
                pelvis: sample(0),
                left_foot: sample(1),
                right_foot: sample(2),
                left_knee: sample(3),
                right_knee: sample(4),
                slope_deg: 0.0,
                avg_normal: [0.0, 0.0, 1.0],
            };
            let mut sum = Vec3::ZERO;
            for s in [&t.left_foot, &t.right_foot, &t.left_knee, &t.right_knee] {
                if s.valid && s.normal[2] >= 0.5 {
                    sum += Vec3::from_array(s.normal);
                }
            }
            if sum.length_squared() < 1e-8 && t.pelvis.valid && t.pelvis.normal[2] >= 0.5 {
                sum = Vec3::from_array(t.pelvis.normal);
            }
            let avg = if sum.length_squared() > 1e-8 {
                sum.normalize()
            } else {
                Vec3::Z
            };
            t.avg_normal = avg.to_array();
            t.slope_deg = avg.z.clamp(-1.0, 1.0).acos().to_degrees();
            out.actor_terrain.push(t);
        }
    }

    // ------------------------------------------------------------- spatial tier

    fn needs_spatial_scan(&self, tick: TickId, actors: &[ActorSnapshot]) -> bool {
        if actors.is_empty() {
            return false;
        }
        if !self.has_scanned
            || tick < self.last_scan_tick
            || tick - self.last_scan_tick >= SCAN_PERIOD_TICKS
            || self.anchors.len() != actors.len()
        {
            return true;
        }
        actors.iter().zip(&self.anchors).any(|(a, anchor)| {
            anchor.handle != a.handle
                || (a.root.position_vec3() - anchor.root).length() > SCAN_MOVE_TRIGGER_M
        })
    }

    fn spatial_scan<B: WorldProbeBackend + ?Sized>(
        &mut self,
        probe: &mut B,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &WorldPerceptionSnapshot,
    ) {
        self.has_scanned = true;
        self.last_scan_tick = tick;
        self.scan_count += 1;
        self.anchors.clear();
        self.ctxs.clear();
        self.raws.clear();
        self.obstacles.clear();
        self.affordances.clear();
        self.ignore.clear();

        for (i, actor) in actors.iter().enumerate() {
            self.anchors.push(ScanAnchor {
                handle: actor.handle,
                root: actor.root.position_vec3(),
            });
            self.ignore.push(actor.handle);
            if let Some(v) = actor.vehicle_handle {
                self.ignore.push(v);
            }
            let terrain = &out.actor_terrain[i];
            let ground_ref = ground_reference(terrain, actor.root.position[2]);
            let pelvis = self.contacts[i][0];
            let pelvis_h = if actor.skeleton.pelvis_height_mm > 0 {
                mm(actor.skeleton.pelvis_height_mm)
            } else {
                FALLBACK_PELVIS_HEIGHT_M
            };
            self.ctxs.push(SceneCtx {
                handle: actor.handle,
                sweep_origin: Vec3::new(pelvis.x, pelvis.y, ground_ref + 0.55 * pelvis_h),
                ground_ref,
            });
        }

        // Vehicles & non-scene peds from the host snapshot (measured extents) take priority.
        self.extract_snapshot_entities();

        self.sweep_stage(probe);
        self.top_stage(probe);
        self.finish_raw_obstacles(probe);

        self.obstacles.sort_unstable_by(|a, b| {
            a.nearest_dist_m
                .total_cmp(&b.nearest_dist_m)
                .then_with(|| {
                    let ea = a.entity.map_or(0, |e| e.raw);
                    let eb = b.entity.map_or(0, |e| e.raw);
                    ea.cmp(&eb)
                })
                .then_with(|| a.center_world[0].total_cmp(&b.center_world[0]))
                .then_with(|| a.center_world[1].total_cmp(&b.center_world[1]))
        });
        self.obstacles.truncate(MAX_OBSTACLES);
    }

    fn nearest_ctx(&self, p: Vec3) -> Option<(usize, f32)> {
        self.ctxs
            .iter()
            .enumerate()
            .map(|(i, c)| (i, (c.sweep_origin - p).truncate().length()))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    fn extract_snapshot_entities(&mut self) {
        // Vehicles (skip any vehicle a scene actor is seated in).
        for vi in 0..self.vehicles.len() {
            let v = self.vehicles[vi];
            if self.ignore.contains(&v.handle) {
                continue;
            }
            let mut best: Option<(usize, f32, Vec3, Vec3)> = None;
            for (ci, c) in self.ctxs.iter().enumerate() {
                let (closest, normal) = obb_closest(v.center, v.rot, v.half, c.sweep_origin);
                let d = (closest - c.sweep_origin).truncate().length();
                if best.is_none_or(|b| d < b.1) {
                    best = Some((ci, d, closest, normal));
                }
            }
            let Some((ci, dist, closest, normal)) = best else {
                continue;
            };
            if dist > NEARBY_ENTITY_RADIUS_M {
                continue;
            }
            if self.obstacles.len() >= MAX_OBSTACLES {
                self.truncated = true;
                continue;
            }
            let origin = self.ctxs[ci].sweep_origin;
            let ground_ref = self.ctxs[ci].ground_ref;
            let n_h = horizontal_unit(normal, horizontal_unit(origin - closest, Vec3::Y));
            self.obstacles.push(WorldObstacle {
                entity: Some(v.handle),
                kind: ObstacleKind::Vehicle,
                center_world: v.center.to_array(),
                half_extents: v.half.to_array(),
                rotation: v.rot.to_array(),
                nearest_dist_m: dist,
                normal_toward_actor: n_h.to_array(),
            });
            let top = v.center.z + v.half.z;
            let edge = Vec3::new(closest.x, closest.y, top);
            let tangent = Vec3::new(-n_h.y, n_h.x, 0.0);
            let span = self.obb_span(v.rot, v.half, tangent);
            self.push_affordance(
                "vehicle",
                Some(v.handle),
                edge,
                n_h,
                top - ground_ref,
                dist,
                span,
            );
        }
        // Non-scene peds.
        for pi in 0..self.peds.len() {
            let ped = self.peds[pi];
            if self.ctxs.iter().any(|c| c.handle == ped.handle) {
                continue;
            }
            let half_h = 0.5 * ped.height_m.max(0.5);
            let center = ped.root + Vec3::new(0.0, 0.0, half_h);
            let half = Vec3::new(0.25, 0.25, half_h);
            let Some((ci, dist)) = self.nearest_ctx(center) else {
                continue;
            };
            if dist > NEARBY_ENTITY_RADIUS_M {
                continue;
            }
            if self.obstacles.len() >= MAX_OBSTACLES {
                self.truncated = true;
                continue;
            }
            let (closest, normal) = obb_closest(center, Quat::IDENTITY, half, self.ctxs[ci].sweep_origin);
            let d = (closest - self.ctxs[ci].sweep_origin).truncate().length();
            self.obstacles.push(WorldObstacle {
                entity: Some(ped.handle),
                kind: ObstacleKind::Ped,
                center_world: center.to_array(),
                half_extents: half.to_array(),
                rotation: Quat::IDENTITY.to_array(),
                nearest_dist_m: d,
                normal_toward_actor: horizontal_unit(normal, Vec3::Y).to_array(),
            });
        }
    }

    fn obb_span(&self, rot: Quat, half: Vec3, tangent: Vec3) -> f32 {
        let axes = [rot * Vec3::X, rot * Vec3::Y, rot * Vec3::Z];
        2.0 * (axes[0].dot(tangent).abs() * half.x
            + axes[1].dot(tangent).abs() * half.y
            + axes[2].dot(tangent).abs() * half.z)
    }

    #[allow(clippy::too_many_arguments)]
    fn push_affordance(
        &mut self,
        kind: &'static str,
        parent: Option<EntityHandle>,
        edge: Vec3,
        normal: Vec3,
        height: f32,
        free_depth: f32,
        span: f32,
    ) {
        if self.affordances.len() >= MAX_AFFORDANCES {
            return;
        }
        let id = affordance_id(kind, parent, edge);
        if self.affordances.iter().any(|a| a.id == id) {
            return;
        }
        self.affordances.push(CachedAffordance {
            id,
            kind,
            edge_world: edge.to_array(),
            normal: normal.to_array(),
            height_above_ground_m: height.max(0.0),
            free_depth_m: free_depth.max(0.0),
            span_m: span.max(0.0),
            parent_entity: parent,
        });
    }

    fn run_spatial_batch<B: WorldProbeBackend + ?Sized>(&mut self, probe: &mut B) {
        self.results.clear();
        self.results.resize(self.req_len, None);
        probe.probe_batch_with_counts(
            &self.requests[..self.req_len],
            &mut self.results,
            &mut self.spatial_probes,
        );
    }

    fn sweep_stage<B: WorldProbeBackend + ?Sized>(&mut self, probe: &mut B) {
        self.req_len = 0;
        let mask = WorldProbeMask::WORLD
            | WorldProbeMask::VEHICLES
            | WorldProbeMask::OBJECTS
            | WorldProbeMask::PEDS;
        for ci in 0..self.ctxs.len() {
            let origin = self.ctxs[ci].sweep_origin;
            for j in 0..SCAN_AZIMUTHS {
                let theta = std::f32::consts::TAU * (j as f32) / (SCAN_AZIMUTHS as f32);
                let dir = Vec3::new(theta.cos(), theta.sin(), 0.0);
                push_request(
                    &mut self.requests,
                    &mut self.req_len,
                    origin,
                    origin + dir * SCAN_RANGE_M,
                    WorldProbeShape::SweptSphere {
                        radius_m: SCAN_RADIUS_M,
                    },
                    mask,
                    &self.ignore,
                );
            }
        }
        self.run_spatial_batch(probe);

        for idx in 0..self.req_len {
            let Some(hit) = self.results[idx] else {
                continue;
            };
            let ci = idx / SCAN_AZIMUTHS;
            let pos = Vec3::from_array(hit.position);
            let n = Vec3::from_array(hit.normal);
            if !pos.is_finite() || !n.is_finite() || n.length_squared() < 1e-8 {
                continue;
            }
            let n = n.normalize();
            if n.z.abs() >= WALKABLE_NORMAL_Z {
                continue; // walkable ground (or ceiling underside), not an obstacle
            }
            if let Some(e) = hit.hit_entity {
                // Entities already extracted from the snapshot keep their measured boxes.
                if self.obstacles.iter().any(|o| o.entity == Some(e)) {
                    continue;
                }
            }
            let n_h = horizontal_unit(n, Vec3::X);
            let dist = (pos - self.ctxs[ci].sweep_origin).truncate().length();
            self.merge_hit(&hit, pos, n_h, dist, ci);
        }
    }

    fn merge_hit(&mut self, hit: &WorldProbeHit, pos: Vec3, n_h: Vec3, dist: f32, ci: usize) {
        let xy = pos.truncate();
        for raw in &mut self.raws {
            let compatible = match (raw.entity, hit.hit_entity) {
                (Some(a), Some(b)) => a == b,
                (None, None) => {
                    let dx = (raw.min_xy - xy).max(xy - raw.max_xy).max(Vec2::ZERO);
                    let rn = raw.normal_dir();
                    let align = rn.dot(n_h);
                    // Same flat wall face (coplanar contacts along its length) or touching blob.
                    let coplanar = align > 0.95 && rn.dot(pos - raw.nearest_pt).abs() < 0.15;
                    coplanar || (align > 0.65 && dx.length() <= 0.5)
                }
                _ => false,
            };
            if !compatible {
                continue;
            }
            raw.normal_sum += n_h;
            raw.min_xy = raw.min_xy.min(xy);
            raw.max_xy = raw.max_xy.max(xy);
            if raw.transform.is_none() {
                raw.transform = hit.entity_transform;
            }
            if dist < raw.nearest_dist {
                raw.nearest_dist = dist;
                raw.nearest_pt = pos;
                raw.ctx = ci;
            }
            return;
        }
        if self.raws.len() < MAX_RAW_OBSTACLES {
            self.raws.push(RawObstacle {
                entity: hit.hit_entity,
                kind: hit.entity_kind,
                transform: hit.entity_transform,
                normal_sum: n_h,
                min_xy: xy,
                max_xy: xy,
                nearest_dist: dist,
                nearest_pt: pos,
                ctx: ci,
                probe_base: 0,
                top_z: None,
                depth_m: 0.0,
            });
        } else {
            self.truncated = true;
        }
    }

    /// Downward rays at increasing inward offsets behind each contact: finds the object's top
    /// surface height and how deep the flat top extends (bench / ledge free depth).
    fn top_stage<B: WorldProbeBackend + ?Sized>(&mut self, probe: &mut B) {
        self.req_len = 0;
        for ri in 0..self.raws.len() {
            let raw = self.raws[ri];
            let ground_ref = self.ctxs[raw.ctx].ground_ref;
            let n = raw.normal_dir();
            self.raws[ri].probe_base = self.req_len;
            for inward in TOP_PROBE_INWARD_M {
                let p = raw.nearest_pt - n * inward;
                push_request(
                    &mut self.requests,
                    &mut self.req_len,
                    Vec3::new(p.x, p.y, ground_ref + TALL_OBSTACLE_M),
                    Vec3::new(p.x, p.y, ground_ref - 0.1),
                    WorldProbeShape::Ray,
                    WorldProbeMask::WORLD | WorldProbeMask::VEHICLES | WorldProbeMask::OBJECTS,
                    &self.ignore,
                );
            }
        }
        self.run_spatial_batch(probe);

        for ri in 0..self.raws.len() {
            let raw = self.raws[ri];
            let ctx = self.ctxs[raw.ctx];
            // A sweep contact guarantees the object reaches at least the sphere's lower edge.
            let min_top = ctx.sweep_origin.z - SCAN_RADIUS_M - 0.05;
            let mut top: Option<f32> = None;
            let mut last_ok: Option<usize> = None;
            for k in 0..TOP_PROBES_PER_OBSTACLE {
                let ok_z = self.results[raw.probe_base + k].and_then(|h| {
                    (h.normal[2] >= WALKABLE_NORMAL_Z && h.position[2] >= min_top)
                        .then_some(h.position[2])
                });
                match (ok_z, top) {
                    (Some(z), None) => {
                        top = Some(z);
                        last_ok = Some(k);
                    }
                    (Some(z), Some(t)) if (z - t).abs() <= 0.08 && last_ok == Some(k.wrapping_sub(1)) => {
                        last_ok = Some(k);
                    }
                    _ => {
                        if top.is_some() {
                            break;
                        }
                    }
                }
            }
            let depth = match (top, last_ok) {
                (Some(_), Some(last)) => {
                    let off = TOP_PROBE_INWARD_M[last];
                    if last + 1 < TOP_PROBES_PER_OBSTACLE {
                        0.5 * (off + TOP_PROBE_INWARD_M[last + 1])
                    } else {
                        off + 0.5 * (off - TOP_PROBE_INWARD_M[last - 1])
                    }
                }
                _ => 0.0,
            };
            self.raws[ri].top_z = top;
            self.raws[ri].depth_m = depth;
        }
    }

    fn finish_raw_obstacles<B: WorldProbeBackend + ?Sized>(&mut self, probe: &mut B) {
        for ri in 0..self.raws.len() {
            if self.obstacles.len() >= MAX_OBSTACLES {
                self.truncated = true;
                break;
            }
            let raw = self.raws[ri];
            let ctx = self.ctxs[raw.ctx];
            let n = raw.normal_dir();
            let tangent = Vec3::new(-n.y, n.x, 0.0);

            let measured = raw
                .entity
                .and_then(|e| probe.entity_half_extents(e))
                .map(Vec3::from_array)
                .filter(|h| h.is_finite() && h.max_element() > 0.01);
            let (center, half, rot, top, span) = match (measured, raw.transform) {
                (Some(h), Some(tf)) if tf.position_vec3().is_finite() => {
                    let c = tf.position_vec3();
                    let rot = tf.rotation_quat();
                    let span = self.obb_span(rot, h, tangent);
                    (c, h, rot, c.z + h.z, span)
                }
                _ => {
                    let n2 = n.truncate();
                    let behind_lo = raw.min_xy - n2 * ESTIMATED_THICKNESS_M;
                    let behind_hi = raw.max_xy - n2 * ESTIMATED_THICKNESS_M;
                    let lo = raw.min_xy.min(behind_lo).min(behind_hi);
                    let hi = raw.max_xy.max(behind_lo).max(behind_hi);
                    let half_xy = (0.5 * (hi - lo)).max(Vec2::splat(0.10));
                    let c_xy = 0.5 * (lo + hi);
                    let bottom = ctx.ground_ref;
                    let top = raw.top_z.unwrap_or(ctx.ground_ref + TALL_OBSTACLE_M);
                    let half_z = (0.5 * (top - bottom)).max(0.05);
                    let hit_span = {
                        let a = raw.min_xy;
                        let b = raw.max_xy;
                        ((b - a).dot(tangent.truncate().abs())).abs()
                    };
                    (
                        Vec3::new(c_xy.x, c_xy.y, bottom + half_z),
                        Vec3::new(half_xy.x, half_xy.y, half_z),
                        Quat::IDENTITY,
                        top,
                        hit_span + 2.0 * SCAN_RADIUS_M,
                    )
                }
            };
            let height = top - ctx.ground_ref;
            let known_top = raw.top_z.is_some() || measured.is_some();
            let tall = !known_top || height >= WALL_MIN_HEIGHT_M;

            let kind = match raw.kind {
                ProbeEntityKind::Vehicle => ObstacleKind::Vehicle,
                ProbeEntityKind::Ped => ObstacleKind::Ped,
                ProbeEntityKind::Object => {
                    if !tall && height >= SEAT_MIN_HEIGHT_M {
                        ObstacleKind::Furniture
                    } else {
                        ObstacleKind::Prop
                    }
                }
                ProbeEntityKind::StaticWorld | ProbeEntityKind::Unknown => {
                    if tall {
                        ObstacleKind::Wall
                    } else {
                        ObstacleKind::StaticWorld
                    }
                }
            };

            self.obstacles.push(WorldObstacle {
                entity: raw.entity,
                kind,
                center_world: center.to_array(),
                half_extents: half.to_array(),
                rotation: rot.to_array(),
                nearest_dist_m: raw.nearest_dist,
                normal_toward_actor: n.to_array(),
            });

            // Affordance extraction.
            let edge = Vec3::new(raw.nearest_pt.x, raw.nearest_pt.y, top);
            let free_depth = if measured.is_some() {
                self.obb_span(rot, half, -n)
            } else {
                raw.depth_m
            };
            let (aff_kind, depth) = if kind == ObstacleKind::Vehicle {
                ("vehicle", free_depth)
            } else if tall {
                ("wall", raw.nearest_dist)
            } else if height < SEAT_MIN_HEIGHT_M {
                continue; // curb / low step: not an affordance
            } else if height < LEDGE_MIN_HEIGHT_M {
                (if span >= 0.9 { "bench" } else { "seat" }, free_depth)
            } else if kind == ObstacleKind::Furniture {
                ("counter", free_depth)
            } else {
                ("ledge", free_depth)
            };
            self.push_affordance(aff_kind, raw.entity, edge, n, height.min(TALL_OBSTACLE_M), depth, span);
        }
    }
}

fn ground_reference(t: &ActorTerrainPerception, root_z: f32) -> f32 {
    let mut sum = 0.0;
    let mut n = 0.0;
    for s in [&t.left_foot, &t.right_foot] {
        if s.valid {
            sum += s.ground_z;
            n += 1.0;
        }
    }
    if n == 0.0 {
        for s in [&t.left_knee, &t.right_knee] {
            if s.valid {
                sum += s.ground_z;
                n += 1.0;
            }
        }
    }
    if n > 0.0 {
        sum / n
    } else if t.pelvis.valid {
        t.pelvis.ground_z
    } else {
        root_z
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        ActorStateFlags, AnatomyIdentityKey, BridgeCapabilities, SkeletonMetrics, SurfaceHit,
        VehicleSnapshot,
    };

    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Ground {
        Flat,
        Slope { tan: f32 },
        Stairs { tread: f32, rise: f32 },
    }

    impl Ground {
        fn eval(self, x: f32) -> (f32, Vec3) {
            match self {
                Ground::Flat => (0.0, Vec3::Z),
                Ground::Slope { tan } => {
                    let n = Vec3::new(-tan, 0.0, 1.0).normalize();
                    (tan * x, n)
                }
                Ground::Stairs { tread, rise } => {
                    if x < 0.0 {
                        (0.0, Vec3::Z)
                    } else {
                        ((x / tread).floor() * rise, Vec3::Z)
                    }
                }
            }
        }
    }

    #[derive(Debug, Clone, Copy)]
    struct TestBox {
        min: Vec3,
        max: Vec3,
        kind: ProbeEntityKind,
        entity: Option<EntityHandle>,
        measured_half: Option<Vec3>,
    }

    #[derive(Debug)]
    struct TestWorld {
        ground: Ground,
        boxes: Vec<TestBox>,
        batches: usize,
    }

    impl TestWorld {
        fn new(ground: Ground) -> Self {
            Self {
                ground,
                boxes: Vec::new(),
                batches: 0,
            }
        }

        fn slab(b: &TestBox, start: Vec3, dir: Vec3, len: f32, r: f32) -> Option<(f32, Vec3)> {
            let lo = (b.min - Vec3::splat(r)).to_array();
            let hi = (b.max + Vec3::splat(r)).to_array();
            let s = start.to_array();
            let d = dir.to_array();
            let (mut t0, mut t1) = (0.0f32, len);
            let mut axis = (0usize, 1.0f32);
            for i in 0..3 {
                if d[i].abs() < 1e-7 {
                    if s[i] < lo[i] || s[i] > hi[i] {
                        return None;
                    }
                } else {
                    let inv = 1.0 / d[i];
                    let (mut a, mut b2) = ((lo[i] - s[i]) * inv, (hi[i] - s[i]) * inv);
                    let mut sign = -1.0;
                    if a > b2 {
                        std::mem::swap(&mut a, &mut b2);
                        sign = 1.0;
                    }
                    if a > t0 {
                        t0 = a;
                        axis = (i, sign);
                    }
                    t1 = t1.min(b2);
                    if t0 > t1 {
                        return None;
                    }
                }
            }
            if t0 <= 0.0 {
                return None;
            }
            let mut n = Vec3::ZERO;
            n[axis.0] = axis.1;
            Some((t0, n))
        }

        fn eval(&self, req: &WorldProbeRequest) -> Option<WorldProbeHit> {
            let start = Vec3::from_array(req.start);
            let end = Vec3::from_array(req.end);
            let delta = end - start;
            let len = delta.length();
            let dir = delta / len;
            let r = match req.shape {
                WorldProbeShape::Ray => 0.0,
                WorldProbeShape::SweptSphere { radius_m } => radius_m,
            };
            let mut best: Option<WorldProbeHit> = None;
            for b in &self.boxes {
                let allowed = match b.kind {
                    ProbeEntityKind::StaticWorld => req.mask.intersects(WorldProbeMask::WORLD),
                    ProbeEntityKind::Vehicle => req.mask.intersects(WorldProbeMask::VEHICLES),
                    ProbeEntityKind::Ped => req.mask.intersects(WorldProbeMask::PEDS),
                    _ => req.mask.intersects(WorldProbeMask::OBJECTS),
                };
                if !allowed || b.entity.is_some_and(|e| req.ignore.contains(&e)) {
                    continue;
                }
                if let Some((t, n)) = Self::slab(b, start, dir, len, r) {
                    if best.is_none_or(|h| t < h.distance) {
                        let c = start + dir * t;
                        let pos = c.clamp(b.min, b.max);
                        let centre = 0.5 * (b.min + b.max);
                        best = Some(WorldProbeHit {
                            position: pos.to_array(),
                            normal: n.to_array(),
                            distance: t,
                            hit_entity: b.entity,
                            entity_kind: b.kind,
                            entity_transform: b
                                .entity
                                .map(|_| TransformPod::from_glam(centre, Quat::IDENTITY)),
                            material_hash: 0,
                        });
                    }
                }
            }
            // Ground: march along the probe.
            let steps = (len / 0.005).ceil() as usize;
            for i in 0..=steps {
                let t = (i as f32 * 0.005).min(len);
                if best.is_some_and(|h| t >= h.distance) {
                    break;
                }
                let p = start + dir * t;
                let (gz, gn) = self.ground.eval(p.x);
                if p.z - r <= gz {
                    let is_horizontal = dir.z.abs() < 1e-5;
                    let normal = match (is_horizontal, self.ground) {
                        (true, Ground::Stairs { .. }) => Vec3::new(-dir.x.signum(), 0.0, 0.0),
                        _ => gn,
                    };
                    best = Some(WorldProbeHit {
                        position: [p.x, p.y, gz],
                        normal: normal.to_array(),
                        distance: t,
                        hit_entity: None,
                        entity_kind: ProbeEntityKind::StaticWorld,
                        entity_transform: None,
                        material_hash: 0,
                    });
                    break;
                }
            }
            best
        }
    }

    impl WorldProbeBackend for TestWorld {
        fn probe_batch(
            &mut self,
            requests: &[WorldProbeRequest],
            results: &mut [Option<WorldProbeHit>],
        ) {
            self.batches += 1;
            assert_eq!(requests.len(), results.len());
            for (req, slot) in requests.iter().zip(results.iter_mut()) {
                *slot = self.eval(req);
            }
        }

        fn probe_batch_with_counts(
            &mut self,
            requests: &[WorldProbeRequest],
            results: &mut [Option<WorldProbeHit>],
            counts: &mut WorldProbeCounts,
        ) {
            self.probe_batch(requests, results);
            let hits = results.iter().flatten().count();
            counts.hits += hits;
            counts.misses += requests.len() - hits;
        }

        fn entity_half_extents(&mut self, entity: EntityHandle) -> Option<[f32; 3]> {
            self.boxes
                .iter()
                .find(|b| b.entity == Some(entity))
                .and_then(|b| b.measured_half.map(|h| h.to_array()))
        }
    }

    fn actor_at(raw: u32, pos: Vec3) -> ActorSnapshot {
        ActorSnapshot {
            handle: EntityHandle::new(raw, 1),
            actor_seed: 1,
            archetype_hash: 0x1000,
            root: TransformPod::from_glam(pos, Quat::IDENTITY),
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: ActorStateFlags::empty(),
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: AnatomyIdentityKey::default(),
        }
    }

    /// Actor + live bones with feet at `foot_xy` offsets on the supplied ground.
    fn standing_actor_on(ground: Ground, root_x: f32) -> (ActorSnapshot, Vec<(u16, TransformPod)>) {
        let a = actor_at(1, Vec3::new(root_x, 0.0, ground.eval(root_x).0));
        let pos = |x: f32, y: f32, dz: f32| {
            let gx = root_x + x;
            TransformPod::from_glam(Vec3::new(gx, y, ground.eval(gx).0 + dz), Quat::IDENTITY)
        };
        let bones = vec![
            (SKEL_PELVIS, pos(0.0, 0.0, 0.95)),
            (SKEL_L_FOOT, pos(0.12, 0.0, 0.10)),
            (SKEL_R_FOOT, pos(-0.12, 0.0, 0.10)),
            (SKEL_L_CALF, pos(0.12, 0.0, 0.48)),
            (SKEL_R_CALF, pos(-0.12, 0.0, 0.48)),
        ];
        (a, bones)
    }

    fn sample(
        scanner: &mut Rage8WorldPerceptionScanner,
        world: &mut TestWorld,
        tick: TickId,
        actors: &[ActorSnapshot],
        out: &mut WorldPerceptionSnapshot,
    ) {
        scanner.sample_with_backend(world, tick, actors, out);
    }

    fn observe(scanner: &mut Rage8WorldPerceptionScanner, bones: &[(u16, TransformPod)]) {
        let snap = WorldSnapshot {
            bones: bones.to_vec(),
            ..WorldSnapshot::default()
        };
        scanner.observe_world(&snap);
    }

    #[test]
    fn sloped_hillside_12_deg_reports_per_contact_heights_and_slope() {
        let tan = 12.0f32.to_radians().tan();
        let ground = Ground::Slope { tan };
        let mut world = TestWorld::new(ground);
        let (mut actor, bones) = standing_actor_on(ground, 1.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);

        let t = out.terrain_for(actor.handle).expect("terrain");
        assert!((t.slope_deg - 12.0).abs() < 0.3, "slope {}", t.slope_deg);
        assert!(t.avg_normal[2] > 0.97 && t.avg_normal[0] < -0.19);
        for (s, x) in [
            (&t.left_foot, 1.12),
            (&t.right_foot, 0.88),
            (&t.left_knee, 1.12),
            (&t.right_knee, 0.88),
        ] {
            assert!(s.valid);
            assert!((s.ground_z - tan * x).abs() < 0.01, "{} vs {}", s.ground_z, tan * x);
        }
        // Foot clearance equals the foot-bone height above the hill under it.
        assert!((t.left_foot.clearance_m - 0.10).abs() < 0.01);
        assert!((t.left_knee.clearance_m - 0.48).abs() < 0.01);
        // A walkable hillside must not be reported as an obstacle or affordance.
        assert!(out.obstacles.is_empty(), "{:?}", out.obstacles);
        assert!(out.affordances.is_empty());
    }

    #[test]
    fn stairs_split_left_and_right_foot_ground_by_one_riser() {
        let ground = Ground::Stairs { tread: 0.30, rise: 0.18 };
        let mut world = TestWorld::new(ground);
        // Straddle the first riser (x = 0): left foot on tread 1, right foot on the floor.
        let (mut actor, mut bones) = standing_actor_on(ground, 0.0);
        bones[1].1.position = [0.12, 0.0, 0.28];
        bones[2].1.position = [-0.12, 0.0, 0.10];
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);
        let t = out.terrain_for(actor.handle).unwrap();
        assert!((t.left_foot.ground_z - 0.0).abs() < 1e-3); // x=0.12 is still tread 0
        // Move left foot onto the second tread (x = 0.42 -> z = 0.18).
        bones[1].1.position = [0.42, 0.0, 0.28];
        observe(&mut scanner, &bones);
        sample(&mut scanner, &mut world, 2, std::slice::from_ref(&actor), &mut out);
        let t = out.terrain_for(actor.handle).unwrap();
        assert!((t.left_foot.ground_z - 0.18).abs() < 1e-3);
        assert!((t.right_foot.ground_z - 0.0).abs() < 1e-3);
        assert!((t.left_foot.clearance_m - 0.10).abs() < 1e-3);
        assert!(t.slope_deg < 1.0, "tread normals are flat");
    }

    fn wall_world(x: f32) -> TestWorld {
        let mut w = TestWorld::new(Ground::Flat);
        w.boxes.push(TestBox {
            min: Vec3::new(x, -3.0, 0.0),
            max: Vec3::new(x + 0.2, 3.0, 3.0),
            kind: ProbeEntityKind::StaticWorld,
            entity: None,
            measured_half: None,
        });
        w
    }

    #[test]
    fn wall_is_one_merged_wall_obstacle_with_wall_affordance() {
        let mut world = wall_world(1.5);
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);

        assert_eq!(out.obstacles.len(), 1, "{:?}", out.obstacles);
        let o = out.obstacles[0];
        assert_eq!(o.kind, ObstacleKind::Wall);
        assert!((o.nearest_dist_m - 1.5).abs() < 0.05, "{}", o.nearest_dist_m);
        assert!(o.normal_toward_actor[0] < -0.9);
        // Estimated box must cover the contact face and reach floor-to-tall.
        assert!(o.center_world[0] + o.half_extents[0] >= 1.5 - 1e-3);
        assert!(o.center_world[2] - o.half_extents[2] <= 0.05);
        assert!(out.affordances.iter().any(|a| a.kind == "wall"));
    }

    #[test]
    fn table_is_furniture_with_counter_affordance_and_measured_extents() {
        let mut world = TestWorld::new(Ground::Flat);
        let table = EntityHandle::new(900, 1);
        world.boxes.push(TestBox {
            min: Vec3::new(1.2, -0.6, 0.0),
            max: Vec3::new(1.9, 0.6, 0.74),
            kind: ProbeEntityKind::Object,
            entity: Some(table),
            measured_half: Some(Vec3::new(0.35, 0.6, 0.37)),
        });
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);

        let o = out.obstacles.iter().find(|o| o.entity == Some(table)).expect("table");
        assert_eq!(o.kind, ObstacleKind::Furniture);
        assert_eq!(o.half_extents, [0.35, 0.6, 0.37]);
        assert!((o.center_world[2] + o.half_extents[2] - 0.74).abs() < 1e-3);
        let aff = out.affordances.iter().find(|a| a.parent_entity == Some(table)).unwrap();
        assert_eq!(aff.kind, "counter");
        assert!((aff.height_above_ground_m - 0.74).abs() < 0.02);
        assert!(aff.span_m > 1.0);
    }

    #[test]
    fn low_prop_becomes_bench_with_measured_free_depth() {
        let mut world = TestWorld::new(Ground::Flat);
        world.boxes.push(TestBox {
            min: Vec3::new(1.1, -1.0, 0.0),
            max: Vec3::new(1.6, 1.0, 0.45),
            kind: ProbeEntityKind::StaticWorld,
            entity: None,
            measured_half: None,
        });
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);
        let aff = out.affordances.iter().find(|a| a.kind == "bench").expect("bench");
        assert!((aff.height_above_ground_m - 0.45).abs() < 0.02);
        assert!(aff.free_depth_m > 0.35 && aff.free_depth_m < 0.8, "{}", aff.free_depth_m);
        assert_eq!(out.obstacles[0].kind, ObstacleKind::StaticWorld);
    }

    #[test]
    fn boulder_is_a_single_static_obstacle_not_one_per_azimuth() {
        let mut world = TestWorld::new(Ground::Flat);
        world.boxes.push(TestBox {
            min: Vec3::new(1.0, -0.4, 0.0),
            max: Vec3::new(1.8, 0.4, 0.9),
            kind: ProbeEntityKind::StaticWorld,
            entity: None,
            measured_half: None,
        });
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);
        assert_eq!(out.obstacles.len(), 1, "{:?}", out.obstacles);
        assert_eq!(out.obstacles[0].kind, ObstacleKind::StaticWorld);
        assert!(out.obstacles[0].nearest_dist_m < 1.1);
        assert!(out.affordances.iter().any(|a| a.kind == "ledge"));
    }

    fn vehicle(handle: EntityHandle, pos: Vec3, half: [f32; 3]) -> VehicleSnapshot {
        VehicleSnapshot {
            handle,
            model_hash: 7,
            class_hash: 0,
            root: TransformPod::from_glam(pos, Quat::IDENTITY),
            velocity: [0.0; 3],
            bounds_half_extents: half,
            seat_count: 2,
            occupants: Vec::new(),
            engine_running: false,
            locked: false,
            health_norm: 1.0,
            plate_hash: 0,
        }
    }

    #[test]
    fn snapshot_vehicle_and_non_scene_ped_are_extracted_with_measured_boxes() {
        let mut world = TestWorld::new(Ground::Flat);
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let veh = EntityHandle::new(500, 1);
        let bystander = actor_at(2, Vec3::new(0.0, 2.5, 0.0));
        let snap = WorldSnapshot {
            bones: bones.clone(),
            actors: vec![actor.clone(), bystander.clone()],
            vehicles: vec![vehicle(veh, Vec3::new(3.0, 0.0, 0.8), [1.0, 2.2, 0.8])],
            ..WorldSnapshot::default()
        };
        let mut scanner = Rage8WorldPerceptionScanner::new();
        scanner.observe_world(&snap);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, std::slice::from_ref(&actor), &mut out);

        let v = out.obstacles.iter().find(|o| o.entity == Some(veh)).expect("vehicle");
        assert_eq!(v.kind, ObstacleKind::Vehicle);
        assert_eq!(v.half_extents, [1.0, 2.2, 0.8]);
        assert!((v.nearest_dist_m - 2.0).abs() < 0.05, "{}", v.nearest_dist_m);
        let p = out.obstacles.iter().find(|o| o.entity == Some(bystander.handle)).expect("ped");
        assert_eq!(p.kind, ObstacleKind::Ped);
        assert!((p.nearest_dist_m - 2.25).abs() < 0.1, "{}", p.nearest_dist_m);
        assert!(!out.obstacles.iter().any(|o| o.entity == Some(actor.handle)));
        let aff = out.affordances.iter().find(|a| a.kind == "vehicle").expect("vehicle affordance");
        assert_eq!(aff.parent_entity, Some(veh));
        assert!((aff.height_above_ground_m - 1.6).abs() < 0.02);
        // Obstacles are sorted nearest-first.
        assert!(out.obstacles.windows(2).all(|w| w[0].nearest_dist_m <= w[1].nearest_dist_m));
    }

    #[test]
    fn vehicle_hit_by_sweep_is_not_duplicated_when_snapshot_has_it() {
        let mut world = TestWorld::new(Ground::Flat);
        let veh = EntityHandle::new(500, 1);
        world.boxes.push(TestBox {
            min: Vec3::new(2.0, -1.0, 0.0),
            max: Vec3::new(4.0, 1.0, 1.6),
            kind: ProbeEntityKind::Vehicle,
            entity: Some(veh),
            measured_half: Some(Vec3::new(1.0, 1.0, 0.8)),
        });
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let snap = WorldSnapshot {
            bones: bones.clone(),
            vehicles: vec![vehicle(veh, Vec3::new(3.0, 0.0, 0.8), [1.0, 1.0, 0.8])],
            ..WorldSnapshot::default()
        };
        let mut scanner = Rage8WorldPerceptionScanner::new();
        scanner.observe_world(&snap);
        let mut out = WorldPerceptionSnapshot::default();
        sample(&mut scanner, &mut world, 1, &[actor], &mut out);
        assert_eq!(out.obstacles.iter().filter(|o| o.entity == Some(veh)).count(), 1);
    }

    #[test]
    #[allow(unsafe_code)]
    fn native_budget_skips_the_third_actors_sweeps_without_creating_misses() {
        use crate::{rdr2_natives, LiveNativeHandlerTable, OpsProbeBackend, ScrNativeCallContext, Win32Rage9Ops};

        unsafe extern "C" fn start(ctx: *mut ScrNativeCallContext) {
            (*ctx).set_result_u64(1);
        }
        unsafe extern "C" fn miss(ctx: *mut ScrNativeCallContext) {
            // Ready, with the hit slot left at zero.
            (*ctx).set_result_u64(2);
        }
        let mut table = LiveNativeHandlerTable::new();
        table.register(rdr2_natives::START_SHAPE_TEST_SWEPT_SPHERE, start);
        table.register(rdr2_natives::START_EXPENSIVE_SYNCHRONOUS_SHAPE_TEST_LOS_PROBE, start);
        table.register(rdr2_natives::GET_SHAPE_TEST_RESULT, miss);
        let ops = Win32Rage9Ops::from_direct_natives(table, None, None, 0);
        let mut backend = OpsProbeBackend(&ops);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let actors = [1, 2, 3].map(|id| actor_at(id, Vec3::ZERO));
        let mut out = WorldPerceptionSnapshot::default();
        scanner.sample_with_backend(&mut backend, 0, &actors, &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(0));
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Spatial {
            probes: WorldProbeCounts { misses: 16, skipped: 8, ..Default::default() },
            truncated: false,
        });
        assert!(out.strict_obstacles_at(0).is_none());
        let evidence = out.obstacle_scan_evidence;
        scanner.sample_with_backend(&mut backend, 1, &actors, &mut out);
        assert_eq!(out.obstacle_scan_evidence, evidence);
        assert_eq!(out.obstacle_scan_tick, Some(0));
        assert!(out.strict_obstacles_at(1).is_none());
    }

    #[test]
    fn cached_truncation_describes_the_original_actor_list() {
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let actors = [1, 2, 3, 4, 5].map(|id| actor_at(id, Vec3::ZERO));
        let mut out = WorldPerceptionSnapshot::default();
        scanner.sample_perception(10, &actors[..4], &mut out);
        let original = out.obstacle_scan_evidence;
        for (tick, count) in [(11, 5), (12, 4)] {
            scanner.sample_perception(tick, &actors[..count], &mut out);
            assert_eq!(out.obstacle_scan_tick, Some(10));
            assert_eq!(out.obstacle_scan_evidence, original);
        }
    }

    #[test]
    fn unsupported_scans_and_dropped_boxes_are_explicit() {
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let actors = [actor_at(1, Vec3::ZERO)];
        let mut out = WorldPerceptionSnapshot::default();
        let mut snapshot = WorldSnapshot::default();
        for i in 0..=MAX_OBSTACLES {
            snapshot.actors.push(actor_at(i as u32 + 2, Vec3::X));
        }
        for truncated in [true, false] {
            scanner.observe_world(&snapshot);
            scanner.force_spatial_scan();
            scanner.sample_perception(8, &actors, &mut out);
            assert_eq!(out.obstacles.len(), MAX_OBSTACLES);
            assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Spatial {
                probes: WorldProbeCounts { unsupported: SCAN_AZIMUTHS, ..Default::default() },
                truncated,
            });
            assert!(out.strict_obstacles_at(8).is_none());
            snapshot.actors.pop();
        }
    }

    #[test]
    fn obstacle_scan_requires_an_actor_and_tracks_tick_rollback() {
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let mut world = wall_world(1.5);
        let actors = [actor_at(1, Vec3::ZERO)];
        let mut out = WorldPerceptionSnapshot {
            obstacle_scan_tick: Some(99),
            ..Default::default()
        };
        sample(&mut scanner, &mut world, 10, &[], &mut out);
        assert_eq!(out.obstacle_scan_tick, None);
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Unknown);
        sample(&mut scanner, &mut world, 11, &actors, &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(11));
        sample(&mut scanner, &mut world, 12, &[], &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(11));
        assert!(out.strict_obstacles_at(12).is_none());
        sample(&mut scanner, &mut world, 11, &actors, &mut out);
        assert_eq!(scanner.spatial_scan_count(), 2);
        sample(&mut scanner, &mut world, 0, &[], &mut out);
        assert_eq!(out.obstacle_scan_tick, None);
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Unknown);
        assert!(out.obstacles.is_empty());
        sample(&mut scanner, &mut world, 0, &actors, &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(0));
        assert_eq!(scanner.spatial_scan_count(), 3);
    }

    #[test]
    fn spatial_tier_is_throttled_to_6_ticks_unless_actor_moves_over_15cm() {
        let mut world = wall_world(1.5);
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let mut scanner = Rage8WorldPerceptionScanner::new();
        observe(&mut scanner, &bones);
        let mut out = WorldPerceptionSnapshot::default();

        sample(&mut scanner, &mut world, 100, std::slice::from_ref(&actor), &mut out);
        assert_eq!(scanner.spatial_scan_count(), 1);
        let first_obstacles = out.obstacles.clone();
        let evidence = out.obstacle_scan_evidence;
        let ObstacleScanEvidence::Spatial { probes, truncated: false } = evidence else {
            panic!("expected a spatial scan");
        };
        assert!(probes.hits > 0);
        assert_eq!(probes.hits + probes.misses, SCAN_AZIMUTHS + TOP_PROBES_PER_OBSTACLE);
        assert!(out.strict_obstacles_at(100).is_none());
        for tick in 101..106 {
            sample(&mut scanner, &mut world, tick, std::slice::from_ref(&actor), &mut out);
            assert_eq!(scanner.spatial_scan_count(), 1, "tick {tick}");
            assert_eq!(out.tick, tick);
            assert_eq!(out.obstacle_scan_tick, Some(100));
            assert_eq!(out.obstacle_scan_evidence, evidence);
            assert!(out.strict_obstacles_at(tick).is_none());
            // Cached obstacles are re-emitted every tick.
            assert_eq!(out.obstacles, first_obstacles);
            assert!(!out.affordances.is_empty());
        }
        sample(&mut scanner, &mut world, 106, std::slice::from_ref(&actor), &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(106));
        assert_eq!(scanner.spatial_scan_count(), 2);

        // 10 cm move: still throttled. 20 cm move: immediate rescan.
        let mut moved = actor.clone();
        moved.root.position[0] += 0.10;
        sample(&mut scanner, &mut world, 107, std::slice::from_ref(&moved), &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(106));
        assert_eq!(scanner.spatial_scan_count(), 2);
        moved.root.position[0] += 0.10;
        sample(&mut scanner, &mut world, 108, &[moved], &mut out);
        assert_eq!(out.obstacle_scan_tick, Some(108));
        assert_eq!(scanner.spatial_scan_count(), 3);
    }

    #[test]
    fn terrain_tier_issues_at_most_five_ground_rays_per_actor_and_caps_at_four_actors() {
        #[derive(Debug, Default)]
        struct Recorder {
            ray_counts: Vec<usize>,
        }
        impl WorldProbeBackend for Recorder {
            fn probe_batch(
                &mut self,
                requests: &[WorldProbeRequest],
                results: &mut [Option<WorldProbeHit>],
            ) {
                self.ray_counts.push(requests.len());
                if requests.iter().all(|r| r.shape == WorldProbeShape::Ray) {
                    assert!(requests.iter().all(|r| r.mask == WorldProbeMask::GROUND_DEFAULT));
                    assert!(requests.iter().all(|r| r.end[2] < r.start[2]));
                }
                results.fill(None);
            }
        }
        let actors: Vec<ActorSnapshot> =
            (1..=6).map(|i| actor_at(i, Vec3::new(i as f32, 0.0, 0.0))).collect();
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let mut rec = Recorder::default();
        let mut out = WorldPerceptionSnapshot::default();
        scanner.sample_with_backend(&mut rec, 1, &actors, &mut out);
        assert_eq!(rec.ray_counts[0], MAX_SCENE_ACTORS * TERRAIN_RAYS_PER_ACTOR);
        assert_eq!(out.actor_terrain.len(), MAX_SCENE_ACTORS);
        assert_eq!(out.actor_dimensions.len(), MAX_SCENE_ACTORS);
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Spatial {
            probes: WorldProbeCounts { unknown: MAX_SCENE_ACTORS * SCAN_AZIMUTHS, ..Default::default() },
            truncated: true,
        });
        assert!(out.actor_terrain.iter().all(|t| !t.pelvis.valid && t.slope_deg == 0.0));
        // Second tick (no scan due): only the terrain batch.
        let before = rec.ray_counts.len();
        scanner.sample_with_backend(&mut rec, 2, &actors, &mut out);
        assert_eq!(rec.ray_counts.len(), before + 1);
    }

    #[test]
    fn dimensions_follow_skeleton_and_wearables() {
        let mut a = actor_at(1, Vec3::ZERO);
        let bare = perceive_actor_dimensions(&a);
        assert!((bare.standing_height_m - 1.785).abs() < 0.02);
        assert!((bare.upper_leg_m - 0.45).abs() < 1e-3);
        assert!(bare.arm_len_m > 0.6 && bare.arm_len_m < 0.9);
        assert!(bare.head_height_m < bare.standing_height_m);
        a.wearables = WearableFlags::HAT;
        let hat = perceive_actor_dimensions(&a);
        assert!((hat.standing_height_m - bare.standing_height_m - 0.10).abs() < 1e-4);
        assert_eq!(hat.wearables, WearableFlags::HAT);
    }

    #[test]
    fn steady_state_reuses_all_scratch_buffers() {
        let mut world = wall_world(1.5);
        world.boxes.push(TestBox {
            min: Vec3::new(-0.5, 1.0, 0.0),
            max: Vec3::new(0.5, 1.6, 0.74),
            kind: ProbeEntityKind::Object,
            entity: Some(EntityHandle::new(901, 1)),
            measured_half: Some(Vec3::new(0.5, 0.3, 0.37)),
        });
        let (mut actor, bones) = standing_actor_on(Ground::Flat, 0.0);
        actor.bone_slice = (0, bones.len() as u16);
        let snap = WorldSnapshot {
            bones: bones.clone(),
            actors: vec![actor.clone()],
            vehicles: vec![vehicle(EntityHandle::new(500, 1), Vec3::new(-3.0, 0.0, 0.8), [1.0, 2.0, 0.8])],
            ..WorldSnapshot::default()
        };
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let mut out = WorldPerceptionSnapshot::with_capacity(4, 32, 16);
        for tick in 0..8 {
            scanner.observe_world(&snap);
            sample(&mut scanner, &mut world, tick, std::slice::from_ref(&actor), &mut out);
        }
        let caps = scanner.buffer_capacities();
        let out_caps = (out.obstacles.capacity(), out.affordances.capacity());
        for tick in 8..200 {
            scanner.observe_world(&snap);
            sample(&mut scanner, &mut world, tick, std::slice::from_ref(&actor), &mut out);
        }
        assert_eq!(scanner.buffer_capacities(), caps);
        assert_eq!((out.obstacles.capacity(), out.affordances.capacity()), out_caps);
        assert!(!out.obstacles.is_empty());
    }

    #[test]
    fn bridge_probe_path_uses_probe_world_batch_for_terrain() {
        #[derive(Debug)]
        struct FloorBridge;
        impl GameBridge for FloorBridge {
            fn capabilities(&self) -> BridgeCapabilities {
                BridgeCapabilities {
                    supports_additive_bone_masks: false,
                    supports_two_bone_ik: false,
                    supports_continuous_euphoria: false,
                    supports_scaleform_hud: false,
                    live: backlot_bridge::CapabilitySet::EMPTY,
                }
            }
            fn capture_snapshot(&mut self, _tick: TickId, _out: &mut WorldSnapshot) {}
            fn execute_commands(
                &mut self,
                _tick: TickId,
                _cmds: &[backlot_bridge::StampedCommand],
            ) -> u32 {
                0
            }
            fn anim_dict_status(&self, _dict: u64) -> backlot_bridge::AnimDictStatus {
                backlot_bridge::AnimDictStatus::Unloaded
            }
            fn raycast_surface(
                &self,
                origin: [f32; 3],
                dir: [f32; 3],
                max_dist: f32,
                _ignore: &[EntityHandle],
            ) -> Option<SurfaceHit> {
                if dir[2] >= -1e-5 {
                    return None;
                }
                let t = (0.25 - origin[2]) / dir[2];
                (t >= 0.0 && t <= max_dist).then_some(SurfaceHit {
                    position: [origin[0], origin[1], 0.25],
                    normal: [0.0, 0.0, 1.0],
                    distance: t,
                    hit_entity: None,
                })
            }
        }
        let actor = actor_at(1, Vec3::new(0.0, 0.0, 0.25));
        let mut scanner = Rage8WorldPerceptionScanner::new();
        let mut out = WorldPerceptionSnapshot::default();
        scanner.sample_with_bridge(&FloorBridge, 1, std::slice::from_ref(&actor), &mut out);
        let t = out.terrain_for(actor.handle).unwrap();
        assert!(t.left_foot.valid && (t.left_foot.ground_z - 0.25).abs() < 1e-5);
        assert!(t.slope_deg < 0.01);
        // Horizontal sweeps fall back to ray semantics in the default bridge impl and hit nothing.
        assert!(out.obstacles.is_empty());
        assert_eq!(out.obstacle_scan_evidence, ObstacleScanEvidence::Spatial {
            probes: WorldProbeCounts { unknown: SCAN_AZIMUTHS, ..Default::default() },
            truncated: false,
        });
    }

    #[test]
    fn provider_trait_drives_owned_probe_backend() {
        let world = wall_world(1.5);
        let mut scanner = Rage8WorldPerceptionScanner::with_probe(world);
        let actor = actor_at(1, Vec3::ZERO);
        let mut out = WorldPerceptionSnapshot::default();
        let provider: &mut dyn WorldPerceptionProvider = &mut scanner;
        provider.sample_perception(5, &[actor], &mut out);
        assert_eq!(out.tick, 5);
        assert_eq!(out.actor_terrain.len(), 1);
        assert_eq!(out.obstacles.len(), 1);
        assert!(scanner.probe_mut().batches >= 2);
    }
}
