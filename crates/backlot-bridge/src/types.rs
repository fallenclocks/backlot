use bitflags::bitflags;
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

pub type TickId = u64;
pub type InternedId = u64;
pub type RegionId = InternedId;
pub type AnimDictHash = u64;
pub type AnimClipHash = u64;
pub type SceneInstanceId = u64;
pub type SkeletonHash = u64;

/// Deterministic 64-bit FNV-1a hash used for canonical UTF-8 keys across DLL boundaries.
pub const fn hash_canonical_str(s: &str) -> InternedId {
    let bytes = s.as_bytes();
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x00000100000001b3);
        i += 1;
    }
    hash
}

/// Standard RAGE Jenkins One-At-A-Time (JOAAT) 32-bit lowercase hash for native anim dicts/assets.
pub const fn joaat(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut hash: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let lower = if b >= b'A' && b <= b'Z' { b + 32 } else { b };
        hash = hash.wrapping_add(lower as u32);
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
        i += 1;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash = hash.wrapping_add(hash << 15);
    hash
}

/// Quantize a millimeter measurement into 5 mm buckets to prevent cache thrashing
/// from sub-millimeter animation/breathing jitter.
pub const fn quantize_mm_5(mm: u16) -> u16 {
    (mm.saturating_add(2) / 5) * 5
}

/// Generational entity handle preventing use-after-recycle bugs in RAGE entity pools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[repr(C)]
pub struct EntityHandle {
    pub raw: u32,
    pub gen: u32,
}

impl EntityHandle {
    pub const INVALID: Self = Self { raw: 0, gen: 0 };

    pub const fn new(raw: u32, gen: u32) -> Self {
        Self { raw, gen }
    }

    pub const fn is_valid(self) -> bool {
        self.raw != 0 || self.gen != 0
    }
}

/// FFI-safe POD transform avoiding 16-byte SIMD alignment pitfalls across DLL boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[repr(C)]
pub struct TransformPod {
    pub position: [f32; 3],
    pub rotation: [f32; 4], // xyzw quaternion
}

impl Default for TransformPod {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl TransformPod {
    pub const IDENTITY: Self = Self {
        position: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };

    pub fn from_glam(position: Vec3, rotation: Quat) -> Self {
        Self {
            position: position.to_array(),
            rotation: rotation.to_array(),
        }
    }

    pub fn position_vec3(&self) -> Vec3 {
        Vec3::from_array(self.position)
    }

    pub fn rotation_quat(&self) -> Quat {
        let q = Quat::from_xyzw(
            self.rotation[0],
            self.rotation[1],
            self.rotation[2],
            self.rotation[3],
        );
        if q.is_finite() && q.length_squared() > 1e-8 {
            q.normalize()
        } else {
            Quat::IDENTITY
        }
    }
}

/// Live skeleton measurements quantized to 5 mm buckets for stable proportion-pair caching.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SkeletonMetrics {
    pub pelvis_height_mm: u16,
    pub shoulder_height_mm: u16,
    pub arm_span_mm: u16,
    pub upper_leg_mm: u16,
    pub lower_leg_mm: u16,
    pub heel_offset_mm: u16,
    /// Front-to-back torso/jacket clearance depth (5 mm quantized) for clip-free contact.
    #[serde(default)]
    pub torso_depth_mm: u16,
    pub hash: SkeletonHash,
}

impl SkeletonMetrics {
    pub fn from_measurements_mm(
        pelvis_height_mm: u16,
        shoulder_height_mm: u16,
        arm_span_mm: u16,
        upper_leg_mm: u16,
        lower_leg_mm: u16,
        heel_offset_mm: u16,
    ) -> Self {
        let q_pelvis = quantize_mm_5(pelvis_height_mm);
        let q_shoulder = quantize_mm_5(shoulder_height_mm);
        let q_arm = quantize_mm_5(arm_span_mm);
        let q_upper_leg = quantize_mm_5(upper_leg_mm);
        let q_lower_leg = quantize_mm_5(lower_leg_mm);
        let q_heel = quantize_mm_5(heel_offset_mm);
        let q_torso = quantize_mm_5(((q_shoulder as f32) * 0.145) as u16);

        let hash = Self::compute_hash(
            q_pelvis,
            q_shoulder,
            q_arm,
            q_upper_leg,
            q_lower_leg,
            q_heel,
            q_torso,
        );

        Self {
            pelvis_height_mm: q_pelvis,
            shoulder_height_mm: q_shoulder,
            arm_span_mm: q_arm,
            upper_leg_mm: q_upper_leg,
            lower_leg_mm: q_lower_leg,
            heel_offset_mm: q_heel,
            torso_depth_mm: q_torso,
            hash,
        }
    }

    /// Override torso/clothing depth (5 mm quantized) and recompute the cache hash.
    pub fn with_torso_depth_mm(mut self, torso_depth_mm: u16) -> Self {
        self.torso_depth_mm = quantize_mm_5(torso_depth_mm);
        self.hash = Self::compute_hash(
            self.pelvis_height_mm,
            self.shoulder_height_mm,
            self.arm_span_mm,
            self.upper_leg_mm,
            self.lower_leg_mm,
            self.heel_offset_mm,
            self.torso_depth_mm,
        );
        self
    }

    const fn compute_hash(
        pelvis: u16,
        shoulder: u16,
        arm: u16,
        upper_leg: u16,
        lower_leg: u16,
        heel: u16,
        torso_depth: u16,
    ) -> SkeletonHash {
        let values = [pelvis, shoulder, arm, upper_leg, lower_leg, heel, torso_depth];
        let mut h: u64 = 0xcbf29ce484222325;
        let mut i = 0;
        while i < values.len() {
            let bytes = values[i].to_le_bytes();
            h ^= bytes[0] as u64;
            h = h.wrapping_mul(0x00000100000001b3);
            h ^= bytes[1] as u64;
            h = h.wrapping_mul(0x00000100000001b3);
            i += 1;
        }
        h
    }

    /// Debug preset approximating a 5'0" (152 cm) humanoid rig.
    pub fn preset_5ft0() -> Self {
        Self::from_measurements_mm(820, 1250, 1500, 390, 380, 20)
    }

    /// Debug preset approximating a 5'10" (178 cm) average humanoid rig.
    pub fn preset_average() -> Self {
        Self::from_measurements_mm(950, 1460, 1780, 450, 440, 25)
    }

    /// Debug preset approximating a 6'5" (196 cm) tall humanoid rig.
    pub fn preset_6ft5() -> Self {
        Self::from_measurements_mm(1060, 1620, 1980, 505, 495, 30)
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct ActorStateFlags: u32 {
        const IS_PLAYER      = 1 << 0;
        const IN_COMBAT      = 1 << 1;
        const RAGDOLL        = 1 << 2;
        const IN_VEHICLE     = 1 << 3;
        const DEAD           = 1 << 4;
        const DOWNED         = 1 << 5;
        const MASKED         = 1 << 6;
        const LETHAL_PENDING = 1 << 7;
    }
}

bitflags! {
    /// RAGE 9 wearable/accessory slots observed by police BOLO descriptions and conditional layers.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    pub struct WearableFlags: u32 {
        const HAT           = 1 << 0;
        const GLASSES       = 1 << 1;
        const MASK          = 1 << 2;
        const JACKET        = 1 << 3;
        const GLOVES        = 1 << 4;
        const BAG           = 1 << 5;
        const EXPOSED_TORSO = 1 << 6;
        const EXPOSED_LOWER = 1 << 7;
        const UNIFORM       = 1 << 8;
    }
}

impl WearableFlags {
    pub fn from_canonical_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hat" => Some(Self::HAT),
            "glasses" => Some(Self::GLASSES),
            "mask" => Some(Self::MASK),
            "jacket" => Some(Self::JACKET),
            "gloves" => Some(Self::GLOVES),
            "bag" => Some(Self::BAG),
            "exposed_torso" => Some(Self::EXPOSED_TORSO),
            "exposed_lower" => Some(Self::EXPOSED_LOWER),
            "uniform" => Some(Self::UNIFORM),
            _ => None,
        }
    }
}

/// RAGE 9 police BOLO ("Be On the Lookout") visual description snapshot for the player.
/// Removing distinctive items (hat, glasses, jacket) or swapping outfits reduces recognition.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct PoliceBoloSnapshot {
    pub active: bool,
    pub described_wearables: WearableFlags,
    pub described_outfit_hash: u64,
    pub described_vehicle_hash: u64,
    pub recognition_confidence: f32,
}

impl PoliceBoloSnapshot {
    /// Compute updated police recognition confidence in `[0.10, 1.0]` (or `0.0` when inactive)
    /// given the actor's current `WearableFlags` and `outfit_hash`.
    pub fn compute_recognition_match(
        self,
        current_wearables: WearableFlags,
        current_outfit_hash: u64,
    ) -> f32 {
        if !self.active {
            return 0.0;
        }
        let mut score = 1.0f32;
        if self.described_outfit_hash != 0 && current_outfit_hash != self.described_outfit_hash {
            score -= 0.25;
        }
        for w in [
            WearableFlags::HAT,
            WearableFlags::GLASSES,
            WearableFlags::JACKET,
            WearableFlags::BAG,
            WearableFlags::UNIFORM,
        ] {
            if self.described_wearables.contains(w) && !current_wearables.contains(w) {
                score -= 0.22;
            } else if !self.described_wearables.contains(w) && current_wearables.contains(w) {
                score -= 0.10;
            }
        }
        if self.described_wearables.contains(WearableFlags::MASK)
            && !current_wearables.contains(WearableFlags::MASK)
        {
            score = (score - 0.55).min(0.25);
        } else if !self.described_wearables.contains(WearableFlags::MASK)
            && current_wearables.contains(WearableFlags::MASK)
        {
            score -= 0.30;
        }
        score.clamp(0.10, 1.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u32)]
pub enum LimbSlot {
    LeftHand = 0,
    RightHand = 1,
    LeftFoot = 2,
    RightFoot = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BonePoseOverride {
    pub bone_id: u16,
    pub local_translation: Option<[f32; 3]>,
    pub local_rotation: Option<[f32; 4]>,
    pub weight: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SurfaceHit {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub distance: f32,
    pub hit_entity: Option<EntityHandle>,
}

/// Result of a synchronous pre-entry slope and bounding-volume clearance probe.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpatialClearance {
    pub clear: bool,
    pub ground_slope_deg: f32,
    pub obstruction_dist_m: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WitnessEvent {
    pub witness: EntityHandle,
    pub subject: EntityHandle,
    pub distance_m: f32,
    pub line_of_sight: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorSnapshot {
    pub handle: EntityHandle,
    pub actor_seed: u64,
    pub archetype_hash: u64,
    pub root: TransformPod,
    pub velocity: [f32; 3],
    pub ground_normal: [f32; 3],
    pub skeleton: SkeletonMetrics,
    pub bone_slice: (u32, u16),
    pub flags: ActorStateFlags,
    #[serde(default)]
    pub wearables: WearableFlags,
    #[serde(default)]
    pub outfit_hash: u64,
    pub health_norm: f32,
    pub stamina_norm: f32,
    pub active_anchor_id: Option<u64>,
    #[serde(default)]
    pub vehicle_handle: Option<EntityHandle>,
    #[serde(default)]
    pub vehicle_seat: Option<i8>,
}

/// First-class RAGE 9 vehicle snapshot with seat/occupant graph for moving-frame interactions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VehicleSnapshot {
    pub handle: EntityHandle,
    pub model_hash: u64,
    pub class_hash: InternedId,
    pub root: TransformPod,
    pub velocity: [f32; 3],
    pub bounds_half_extents: [f32; 3],
    pub seat_count: u8,
    pub occupants: Vec<(i8, EntityHandle)>,
    pub engine_running: bool,
    pub locked: bool,
    pub health_norm: f32,
    pub plate_hash: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorSnapshot {
    pub anchor_id: u64,
    pub anchor_type: InternedId,
    pub transform: TransformPod,
    pub bounds_half_extents: [f32; 3],
    pub host_entity: Option<EntityHandle>,
    /// Optional parent entity (e.g. moving vehicle, boat, elevator, furniture prop).
    #[serde(default)]
    pub parent_entity: Option<EntityHandle>,
    /// Optional bone hash on `parent_entity` when attached to a moving vehicle/prop bone.
    #[serde(default)]
    pub parent_bone_hash: u32,
    pub reserved_by: Option<SceneInstanceId>,
}

/// Pre-allocated per-tick world snapshot reused in-place with zero runtime heap allocations.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorldSnapshot {
    pub tick: TickId,
    pub sim_time_sec: f64,
    pub delta_sec: f32,
    #[serde(default)]
    pub game_clock_sec: f64,
    pub player_handle: EntityHandle,
    pub lock_on_target: Option<EntityHandle>,
    pub wanted_level: u8,
    #[serde(default)]
    pub police_bolo: PoliceBoloSnapshot,
    pub time_of_day_sec: u32,
    pub weather_hash: InternedId,
    pub venue_tag: InternedId,
    pub beat_bpm: f32,
    pub beat_phase: f32,
    pub actors: Vec<ActorSnapshot>,
    #[serde(default)]
    pub vehicles: Vec<VehicleSnapshot>,
    pub bones: Vec<(u16, TransformPod)>,
    pub anchors: Vec<AnchorSnapshot>,
    pub witnesses: Vec<WitnessEvent>,
    /// Animation dictionaries confirmed loaded and resident on this tick (prevents T-posing).
    #[serde(default)]
    pub loaded_anim_dicts: Vec<AnimDictHash>,
}

impl WorldSnapshot {
    pub fn with_capacity(actors: usize, bones: usize, anchors: usize, witnesses: usize) -> Self {
        Self {
            actors: Vec::with_capacity(actors),
            vehicles: Vec::with_capacity(16),
            bones: Vec::with_capacity(bones),
            anchors: Vec::with_capacity(anchors),
            witnesses: Vec::with_capacity(witnesses),
            loaded_anim_dicts: Vec::with_capacity(16),
            ..Self::default()
        }
    }

    /// Clears all collections while preserving their heap allocations for the next tick.
    pub fn clear_in_place(&mut self) {
        self.tick = 0;
        self.sim_time_sec = 0.0;
        self.delta_sec = 0.0;
        self.game_clock_sec = 0.0;
        self.player_handle = EntityHandle::INVALID;
        self.lock_on_target = None;
        self.wanted_level = 0;
        self.police_bolo = PoliceBoloSnapshot::default();
        self.time_of_day_sec = 0;
        self.weather_hash = 0;
        self.venue_tag = 0;
        self.beat_bpm = 0.0;
        self.beat_phase = 0.0;
        self.actors.clear();
        self.vehicles.clear();
        self.bones.clear();
        self.anchors.clear();
        self.witnesses.clear();
        self.loaded_anim_dicts.clear();
    }

    /// Returns the bone transform slice belonging to `actor`.
    pub fn bones_for(&self, actor: &ActorSnapshot) -> &[(u16, TransformPod)] {
        let start = actor.bone_slice.0 as usize;
        let end = start.saturating_add(actor.bone_slice.1 as usize);
        if end <= self.bones.len() {
            &self.bones[start..end]
        } else {
            &[]
        }
    }

    /// Deterministic hash of the snapshot contents for trace regression diffing.
    pub fn content_hash(&self) -> u64 {
        let bytes = serde_json::to_vec(self).unwrap_or_default();
        let mut h: u64 = 0xcbf29ce484222325;
        for b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x00000100000001b3);
        }
        h
    }
}
