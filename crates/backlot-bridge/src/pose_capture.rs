//! Read-only post-command observations. No command or cached perception fallback.
use crate::{EntityHandle, InternedId, SceneInstanceId, TickId, TransformPod};
use serde::{Deserialize, Serialize};

pub const MAX_FIXED_BOXES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoseQuery {
    pub tick: TickId,
    pub scene_id: SceneInstanceId,
    pub player: EntityHandle,
    pub target: EntityHandle,
    pub prop_hash: InternedId,
    pub model_hash: u32,
    pub target_bone: u16,
}

/// Native world reads of the attached object and both skeletal reference points.
/// The target reference bone is not itself the contact surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObservedPose {
    pub query: PoseQuery,
    pub prop_raw: u32,
    pub attachment_seq: u64,
    pub world_from_prop: TransformPod,
    pub socket_bone: u16,
    pub socket_world_m: [f32; 3],
    pub target_world_m: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ObservedBox {
    pub tick: TickId,
    pub raw: u32,
    pub model_hash: u32,
    pub center_world: [f32; 3],
    pub half_extents: [f32; 3],
    pub rotation: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixedObject {
    pub raw: u32,
    pub model_hash: u32,
}

/// A reviewed closed set of forbidden objects in a controlled scene. The
/// provider checks the inventory at every sample. It cannot discover omissions
/// from the operator's survey. Local coordinates use the engine model pivot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoseCapturePlan {
    pub session_id: String,
    pub scenario: String,
    pub scene_id: SceneInstanceId,
    pub node_id: String,
    pub contact_index: usize,
    pub source_socket: String,
    pub target_socket: String,
    pub player: EntityHandle,
    pub target: EntityHandle,
    pub prop_model: String,
    pub calibration_source: String,
    pub axis_local_m: [[f32; 3]; 2],
    pub radius_m: f32,
    pub coverage_source: String,
    pub expected_boxes: usize,
    pub objects: Vec<FixedObject>,
    pub max_ticks: u32,
}

impl PoseCapturePlan {
    pub fn validate(&self) -> Result<(), &'static str> {
        for s in [
            &self.session_id,
            &self.scenario,
            &self.node_id,
            &self.source_socket,
            &self.target_socket,
            &self.prop_model,
            &self.calibration_source,
            &self.coverage_source,
        ] {
            if s.is_empty() || s.len() > 256 || s.trim() != s || s.chars().any(char::is_control) {
                return Err(
                    "capture identifiers and sources must be nonblank and at most 256 bytes",
                );
            }
        }
        if !(1..=3600).contains(&self.max_ticks)
            || self.scene_id == 0
            || self.player.raw == self.target.raw
            || [self.player, self.target]
                .iter()
                .any(|h| !h.is_valid() || h.gen == 0)
        {
            return Err("invalid capture window, scene or actor identities");
        }
        if !(1..=MAX_FIXED_BOXES).contains(&self.expected_boxes)
            || self.objects.len() != self.expected_boxes
        {
            return Err("provide every object in a surveyed set of 1 to 32 fixed boxes");
        }
        for (i, object) in self.objects.iter().enumerate() {
            if object.raw == 0
                || object.model_hash == 0
                || [self.player.raw, self.target.raw].contains(&object.raw)
                || self.objects[..i].iter().any(|b| b.raw == object.raw)
            {
                return Err("invalid, duplicate or participating fixed object");
            }
        }
        let [a, b] = self.axis_local_m.map(glam::Vec3::from_array);
        let length = a.distance(b);
        if !self.radius_m.is_finite()
            || self.radius_m <= 0.0
            || !length.is_finite()
            || length <= 0.0
        {
            return Err("invalid local capsule calibration");
        }
        Ok(())
    }

    /// Preserve the ordered model-local endpoints. Reject degenerate or
    /// non-rigid results before they can be serialized as measurements.
    pub fn world_axis(&self, pose: &ObservedPose) -> Option<[[f32; 3]; 2]> {
        let tf = pose.world_from_prop;
        let q = glam::Quat::from_array(tf.rotation);
        if !q.is_finite()
            || (q.length() - 1.0).abs() > 1e-3
            || !pose
                .socket_world_m
                .iter()
                .chain(&pose.target_world_m)
                .all(|v| v.is_finite())
            || pose.attachment_seq == 0
            || pose.prop_raw == 0
            || pose.socket_bone == 0
            || pose.query.target_bone == 0
            || [self.player.raw, self.target.raw].contains(&pose.prop_raw)
            || self.objects.iter().any(|b| b.raw == pose.prop_raw)
        {
            return None;
        }
        let local = self.axis_local_m.map(glam::Vec3::from_array);
        let world = local.map(|p| tf.position_vec3() + q.normalize() * p);
        let length = world[0].distance(world[1]);
        (length > 0.0 && (length - local[0].distance(local[1])).abs() <= 0.0005)
            .then(|| world.map(|v| v.to_array()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureFailure {
    TickFailed,
    SceneMismatch,
    ActorMismatch,
    ContactMismatch,
    PoseUnavailable,
    Stale,
    InvalidPose,
    AttachmentChanged,
    BoxUnavailable,
    BoxMismatch,
    BoxMoved,
    IncompleteCoverage,
    RigChanged,
}

/// Bound live binding names without allocating on the fiber. Only the IPC
/// thread converts this representation into a list of strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoneNames {
    data: [u8; 1536],
    used: usize,
}

impl Default for BoneNames {
    fn default() -> Self {
        Self {
            data: [0; 1536],
            used: 0,
        }
    }
}

impl BoneNames {
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        std::str::from_utf8(&self.data[..self.used])
            .expect("only complete UTF-8 names are stored")
            .split_terminator('\0')
    }

    pub fn push(&mut self, name: &str) -> Option<()> {
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return None;
        }
        if self.iter().any(|n| n == name) {
            return Some(());
        }
        let end = self.used.checked_add(name.len())?;
        if end >= self.data.len() {
            return None;
        }
        self.data[self.used..end].copy_from_slice(name.as_bytes());
        self.used = end + 1;
        Some(())
    }
}

impl Serialize for BoneNames {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for BoneNames {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut names = Self::default();
        for name in Vec::<String>::deserialize(d)? {
            names
                .push(&name)
                .ok_or_else(|| serde::de::Error::custom("invalid facial binding list"))?;
        }
        Ok(names)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RigBindings {
    pub player: BoneNames,
    pub target: BoneNames,
    pub has_forearm_roll_helper: bool,
    pub player_signature: u64,
    pub target_signature: u64,
}

/// Native observations. The mask indexes RAGE9_BIPED_V1_FINGER_BONES in
/// order and measures active layer writes, not anatomical finger curl.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RigSample {
    pub tick: TickId,
    pub lip_upper_world_m: [f32; 3],
    pub lip_lower_world_m: [f32; 3],
    pub active_finger_mask: u64,
    pub facial_max_scale_deviation: f32,
    pub terrain_clearance_error_mm: f32,
    pub observed_elbow_twist_deg: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ArmSolve {
    /// Optional on older recordings. This is pre-blend solver output, never native observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<ArmDiagnostic>,
    pub tick: TickId,
    pub wrist_clamped: bool,
    pub elbow_twist_deg: f32,
}

/// The selected pose, after all swivel and lever-arm iterations. Excess is
/// the magnitude trimmed from the selected request in each independent limit.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ArmDiagnostic {
    pub position_weight: f32,
    /// Distance trimmed by the two-bone wrist reach guard after shoulder assist.
    pub reach_excess_mm: f32,
    pub target_world_m: [f32; 3],
    pub solved_world_m: [f32; 3],
    pub source_offset_local_m: [f32; 3],
    pub twist_excess_deg: f32,
    pub swing_excess_deg: f32,
    pub elbow_twist_deg: f32,
}

impl ArmDiagnostic {
    pub fn wrist_clamped(self) -> bool {
        self.twist_excess_deg > 0.0 || self.swing_excess_deg > 0.0
    }

    pub fn residual_mm(self) -> f32 {
        glam::Vec3::from_array(self.target_world_m)
            .distance(glam::Vec3::from_array(self.solved_world_m)) * 1000.0
    }
}

/// Monotonic diagnostics around a guarded simulation tick and its reads.
/// Hook errors can include exceptions already counted in caught_seh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeCounters {
    pub native_failures: u64,
    pub hook_errors: u64,
    pub caught_seh: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeInterval {
    pub before: ProbeCounters,
    pub after: ProbeCounters,
}

/// Contact estimates from the scene solver, distinct from post-command
/// native measurements of the actual object and skeletal reference points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SolverContact {
    pub tick: TickId,
    pub depth_m: f32,
    pub radial_offset_m: [f32; 2],
    pub entry_contact: bool,
}

/// One indivisible capture event. The cursor indexes this dedicated trace,
/// independently of the free-form live diagnostics ring.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PoseAttempt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig: Option<RigSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arm: Option<ArmSolve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faults: Option<ProbeInterval>,
    pub trace_seq: u64,
    pub tick: TickId,
    pub solver_contact: Option<SolverContact>,
    pub pose: Option<ObservedPose>,
    pub axis_world_m: Option<[[f32; 3]; 2]>,
    pub obstacle_scan_tick: Option<TickId>,
    pub coverage_complete: bool,
    pub failure: Option<CaptureFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStop {
    Requested,
    Limit,
    Safety,
    Rollback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapturePhase {
    AfterCommands,
}

/// The fixed geometry is shared by all successful events. Missing ticks,
/// overwritten events and read failures invalidate a continuous recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseCapturePage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rig_bindings: Option<Box<RigBindings>>,
    pub capture_id: u64,
    pub plan: PoseCapturePlan,
    pub phase: CapturePhase,
    pub boxes: Vec<ObservedBox>,
    pub attempts: Vec<PoseAttempt>,
    pub next_cursor: u64,
    pub oldest_seq: u64,
    pub latest_seq: u64,
    pub dropped: u64,
    pub gaps: u64,
    pub failed: u64,
    pub stale: u64,
    pub stopped: Option<CaptureStop>,
}
