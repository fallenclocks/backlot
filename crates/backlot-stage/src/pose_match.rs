use std::collections::BTreeMap;

use backlot_bridge::bones::{
    solve_fk_world_bones_layered, SKEL_HEAD, SKEL_L_FOOT, SKEL_L_HAND, SKEL_PELVIS, SKEL_R_FOOT,
    SKEL_R_HAND,
};
use backlot_bridge::{SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::bclip::{Bclip, BclipFlags};
use crate::rig_profile::{solve_fk_with_profile, RigProfile};

/// Default feature-extraction sample rate in Hz.
pub const POSE_MATCH_SAMPLE_HZ: f32 = 30.0;

/// Contact graph bitmask flags for [`PoseFeature::active_contact_mask`].
pub const CONTACT_BIT_L_HAND: u32 = 1 << 0;
pub const CONTACT_BIT_R_HAND: u32 = 1 << 1;
pub const CONTACT_BIT_L_FOOT: u32 = 1 << 2;
pub const CONTACT_BIT_R_FOOT: u32 = 1 << 3;
pub const CONTACT_BIT_HEAD: u32 = 1 << 4;
pub const CONTACT_BIT_PELVIS: u32 = 1 << 5;

const fn default_identity_quat() -> [f32; 4] {
    [0.0, 0.0, 0.0, 1.0]
}

/// Controls how an incoming transition selects the entry time into a target clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryMatchMode {
    #[default]
    None,
    BestPose,
    MatchPhase,
}

impl EntryMatchMode {
    /// Parse an `EntryMatchMode` from its canonical or common string representation.
    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "best_pose" | "bestpose" | "best-pose" => Some(Self::BestPose),
            "match_phase" | "matchphase" | "match-phase" => Some(Self::MatchPhase),
            _ => None,
        }
    }

    /// Decode an `EntryMatchMode` from a compact `u8` discriminant.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::None),
            1 => Some(Self::BestPose),
            2 => Some(Self::MatchPhase),
            _ => None,
        }
    }

    /// Encode this `EntryMatchMode` as a compact `u8` discriminant.
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::None => 0,
            Self::BestPose => 1,
            Self::MatchPhase => 2,
        }
    }
}

/// Pelvis-local kinematic feature vector sampled at a single instant in time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseFeature {
    pub time_sec: f32,
    pub normalized_phase: f32,
    pub pelvis_height_m: f32,
    pub pelvis_vel_local: [f32; 3],
    pub l_hand_pos: [f32; 3],
    pub l_hand_vel: [f32; 3],
    pub r_hand_pos: [f32; 3],
    pub r_hand_vel: [f32; 3],
    pub l_foot_pos: [f32; 3],
    pub l_foot_vel: [f32; 3],
    pub r_foot_pos: [f32; 3],
    pub r_foot_vel: [f32; 3],
    pub head_pos: [f32; 3],
    pub head_vel: [f32; 3],
    #[serde(default = "default_identity_quat")]
    pub pelvis_rot: [f32; 4],
    #[serde(default)]
    pub active_contact_mask: u32,
}

impl PoseFeature {
    /// Return a copy of this feature with `active_contact_mask` set.
    pub fn with_contact_mask(mut self, mask: u32) -> Self {
        self.active_contact_mask = mask;
        self
    }
}

/// Configurable per-channel weights for [`EntryMatchMode::BestPose`] distance evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseMatchWeights {
    pub pelvis_height: f32,
    pub pelvis_vel: f32,
    pub hand_pos: f32,
    pub hand_vel: f32,
    pub foot_pos: f32,
    pub foot_vel: f32,
    pub head_pos: f32,
    pub head_vel: f32,
    pub phase: f32,
    pub pelvis_rot: f32,
    pub contact_mismatch: f32,
}

impl Default for PoseMatchWeights {
    fn default() -> Self {
        Self {
            pelvis_height: 1.5,
            pelvis_vel: 0.35,
            hand_pos: 1.2,
            hand_vel: 0.25,
            foot_pos: 1.5,
            foot_vel: 0.30,
            head_pos: 0.8,
            head_vel: 0.15,
            phase: 0.1,
            pelvis_rot: 1.0,
            contact_mismatch: 2.5,
        }
    }
}

/// Pre-extracted 30 Hz pose feature table for a [`Bclip`].
#[derive(Debug, Clone)]
pub struct BclipPoseFeatures {
    pub sample_hz: f32,
    pub duration_sec: f32,
    pub features: Vec<PoseFeature>,
}

/// Root-bone-local kinematic feature vector for an arbitrary [`RigProfile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GenericPoseFeature {
    pub time_sec: f32,
    pub normalized_phase: f32,
    pub root_height_m: f32,
    pub root_vel_local: [f32; 3],
    pub bone_positions: Vec<(u16, [f32; 3])>,
    pub bone_velocities: Vec<(u16, [f32; 3])>,
}

/// Pre-extracted 30 Hz pose feature table for a [`Bclip`] evaluated against an arbitrary [`RigProfile`].
#[derive(Debug, Clone)]
pub struct GenericBclipPoseFeatures {
    pub profile_id: String,
    pub sample_hz: f32,
    pub duration_sec: f32,
    pub features: Vec<GenericPoseFeature>,
}

/// Intermediate pelvis-local position sample before finite-difference velocity computation.
#[derive(Debug, Clone, Copy)]
struct LocalPoseSample {
    time_sec: f32,
    normalized_phase: f32,
    pelvis_height_m: f32,
    pelvis_world_pos: Vec3,
    pelvis_world_rot: Quat,
    l_hand_pos: Vec3,
    r_hand_pos: Vec3,
    l_foot_pos: Vec3,
    r_foot_pos: Vec3,
    head_pos: Vec3,
}

impl BclipPoseFeatures {
    /// Apply `mask` to `active_contact_mask` across all sampled features in this clip table.
    pub fn set_contact_mask_all(&mut self, mask: u32) {
        for f in &mut self.features {
            f.active_contact_mask = mask;
        }
    }

    /// Extract 30 Hz pelvis-local pose features and finite-difference velocities from `clip`.
    pub fn extract_from_bclip(clip: &Bclip, skel: SkeletonMetrics) -> Self {
        let frames = clip.header.frame_count as usize;
        if frames == 0 {
            return Self {
                sample_hz: POSE_MATCH_SAMPLE_HZ,
                duration_sec: 0.0,
                features: Vec::new(),
            };
        }

        let fps = clip.header.fps.max(1) as f32;
        let looping = clip.header.flags.contains(BclipFlags::LOOPING);
        let additive = clip.header.flags.contains(BclipFlags::ADDITIVE);
        let raw_duration = if clip.header.duration_ms > 0 {
            clip.header.duration_ms as f32 / 1000.0
        } else if frames > 1 {
            if looping {
                frames as f32 / fps
            } else {
                (frames - 1) as f32 / fps
            }
        } else {
            0.0
        };
        let duration_sec = if raw_duration.is_finite() && raw_duration > 0.0 {
            raw_duration
        } else {
            0.0
        };

        let step_sec = 1.0 / POSE_MATCH_SAMPLE_HZ;
        let sample_times: Vec<f32> = if frames == 1 || duration_sec <= 0.0 {
            vec![0.0]
        } else if looping {
            let count = ((duration_sec * POSE_MATCH_SAMPLE_HZ).round() as usize).max(1);
            (0..count)
                .map(|i| (i as f32 * step_sec).min(duration_sec))
                .collect()
        } else {
            let count = ((duration_sec * POSE_MATCH_SAMPLE_HZ).floor() as usize + 1).max(1);
            (0..count)
                .map(|i| (i as f32 * step_sec).min(duration_sec))
                .collect()
        };

        let mut samples = Vec::with_capacity(sample_times.len());
        for &t in &sample_times {
            let sampled = clip.sample(t);
            let world_bones = solve_fk_world_bones_layered(
                TransformPod::IDENTITY,
                skel,
                &[(&sampled.bone_poses, additive, 1.0)],
            );
            let local = extract_local_sample(
                &world_bones,
                TransformPod::IDENTITY,
                t,
                sampled.normalized_phase,
            );
            samples.push(local);
        }

        let n = samples.len();
        let mut features = Vec::with_capacity(n);
        for i in 0..n {
            let curr = samples[i];
            let (
                pelvis_vel_local,
                l_hand_vel,
                r_hand_vel,
                l_foot_vel,
                r_foot_vel,
                head_vel,
            ) = if n <= 1 {
                (
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Vec3::ZERO,
                    Vec3::ZERO,
                )
            } else if looping {
                let prev_idx = if i == 0 { n - 1 } else { i - 1 };
                let next_idx = if i + 1 == n { 0 } else { i + 1 };
                let prev = samples[prev_idx];
                let next = samples[next_idx];
                let dt = (2.0 * step_sec).max(1e-6);
                let inv_dt = 1.0 / dt;
                let pelvis_world_vel = (next.pelvis_world_pos - prev.pelvis_world_pos) * inv_dt;
                let pelvis_vel = curr.pelvis_world_rot.inverse() * pelvis_world_vel;
                (
                    sanitize_vec3(pelvis_vel),
                    sanitize_vec3((next.l_hand_pos - prev.l_hand_pos) * inv_dt),
                    sanitize_vec3((next.r_hand_pos - prev.r_hand_pos) * inv_dt),
                    sanitize_vec3((next.l_foot_pos - prev.l_foot_pos) * inv_dt),
                    sanitize_vec3((next.r_foot_pos - prev.r_foot_pos) * inv_dt),
                    sanitize_vec3((next.head_pos - prev.head_pos) * inv_dt),
                )
            } else {
                let prev_idx = i.saturating_sub(1);
                let next_idx = (i + 1).min(n - 1);
                let prev = samples[prev_idx];
                let next = samples[next_idx];
                let dt = (next.time_sec - prev.time_sec).max(1e-6);
                let inv_dt = 1.0 / dt;
                let pelvis_world_vel = (next.pelvis_world_pos - prev.pelvis_world_pos) * inv_dt;
                let pelvis_vel = curr.pelvis_world_rot.inverse() * pelvis_world_vel;
                (
                    sanitize_vec3(pelvis_vel),
                    sanitize_vec3((next.l_hand_pos - prev.l_hand_pos) * inv_dt),
                    sanitize_vec3((next.r_hand_pos - prev.r_hand_pos) * inv_dt),
                    sanitize_vec3((next.l_foot_pos - prev.l_foot_pos) * inv_dt),
                    sanitize_vec3((next.r_foot_pos - prev.r_foot_pos) * inv_dt),
                    sanitize_vec3((next.head_pos - prev.head_pos) * inv_dt),
                )
            };

            features.push(PoseFeature {
                time_sec: curr.time_sec,
                normalized_phase: curr.normalized_phase,
                pelvis_height_m: curr.pelvis_height_m,
                pelvis_vel_local: pelvis_vel_local.to_array(),
                l_hand_pos: curr.l_hand_pos.to_array(),
                l_hand_vel: l_hand_vel.to_array(),
                r_hand_pos: curr.r_hand_pos.to_array(),
                r_hand_vel: r_hand_vel.to_array(),
                l_foot_pos: curr.l_foot_pos.to_array(),
                l_foot_vel: l_foot_vel.to_array(),
                r_foot_pos: curr.r_foot_pos.to_array(),
                r_foot_vel: r_foot_vel.to_array(),
                head_pos: curr.head_pos.to_array(),
                head_vel: head_vel.to_array(),
                pelvis_rot: curr.pelvis_world_rot.normalize().to_array(),
                active_contact_mask: 0,
            });
        }

        Self {
            sample_hz: POSE_MATCH_SAMPLE_HZ,
            duration_sec,
            features,
        }
    }

    /// Extract a [`PoseFeature`] from live world-space bone transforms and an optional
    /// previous frame for finite-difference velocity estimation.
    pub fn extract_live_feature(
        world_bones: &[(u16, TransformPod)],
        prev_world_bones: Option<&[(u16, TransformPod)]>,
        root: TransformPod,
        dt: f32,
        current_phase: f32,
    ) -> PoseFeature {
        let phase = if current_phase.is_finite() {
            current_phase.rem_euclid(1.0)
        } else {
            0.0
        };
        let curr = extract_local_sample(world_bones, root, 0.0, phase);

        let (
            pelvis_vel_local,
            l_hand_vel,
            r_hand_vel,
            l_foot_vel,
            r_foot_vel,
            head_vel,
        ) = if let Some(prev_bones) = prev_world_bones.filter(|_| dt.is_finite() && dt > 1e-6) {
            let prev = extract_local_sample(prev_bones, root, 0.0, phase);
            let inv_dt = 1.0 / dt;
            let pelvis_world_vel = (curr.pelvis_world_pos - prev.pelvis_world_pos) * inv_dt;
            let pelvis_vel = curr.pelvis_world_rot.inverse() * pelvis_world_vel;
            (
                sanitize_vec3(pelvis_vel),
                sanitize_vec3((curr.l_hand_pos - prev.l_hand_pos) * inv_dt),
                sanitize_vec3((curr.r_hand_pos - prev.r_hand_pos) * inv_dt),
                sanitize_vec3((curr.l_foot_pos - prev.l_foot_pos) * inv_dt),
                sanitize_vec3((curr.r_foot_pos - prev.r_foot_pos) * inv_dt),
                sanitize_vec3((curr.head_pos - prev.head_pos) * inv_dt),
            )
        } else {
            (
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::ZERO,
                Vec3::ZERO,
            )
        };

        let root_rot = root.rotation_quat();
        let rel_pelvis_rot = (root_rot.inverse() * curr.pelvis_world_rot).normalize();
        PoseFeature {
            time_sec: 0.0,
            normalized_phase: curr.normalized_phase,
            pelvis_height_m: curr.pelvis_height_m,
            pelvis_vel_local: pelvis_vel_local.to_array(),
            l_hand_pos: curr.l_hand_pos.to_array(),
            l_hand_vel: l_hand_vel.to_array(),
            r_hand_pos: curr.r_hand_pos.to_array(),
            r_hand_vel: r_hand_vel.to_array(),
            l_foot_pos: curr.l_foot_pos.to_array(),
            l_foot_vel: l_foot_vel.to_array(),
            r_foot_pos: curr.r_foot_pos.to_array(),
            r_foot_vel: r_foot_vel.to_array(),
            head_pos: curr.head_pos.to_array(),
            head_vel: head_vel.to_array(),
            pelvis_rot: rel_pelvis_rot.to_array(),
            active_contact_mask: 0,
        }
    }

    /// Find the best transition entry `(time_sec, cost)` in this clip for `query`.
    pub fn find_best_transition_frame(
        &self,
        query: &PoseFeature,
        mode: EntryMatchMode,
        weights: &PoseMatchWeights,
    ) -> (f32, f32) {
        if self.features.is_empty() || mode == EntryMatchMode::None {
            return (0.0, 0.0);
        }

        let n = self.features.len();
        match mode {
            EntryMatchMode::None => (0.0, 0.0),
            EntryMatchMode::MatchPhase => {
                let mut best_idx = 0usize;
                let mut best_dist = f32::INFINITY;
                for (i, feat) in self.features.iter().enumerate() {
                    let dist = circular_phase_distance(query.normalized_phase, feat.normalized_phase);
                    if dist < best_dist {
                        best_dist = dist;
                        best_idx = i;
                    }
                }
                (self.features[best_idx].time_sec, best_dist)
            }
            EntryMatchMode::BestPose => {
                // Stride-2 coarse scan.
                let mut best_coarse_idx = 0usize;
                let mut best_coarse_cost = f32::INFINITY;
                for i in (0..n).step_by(2) {
                    let cost = weighted_pose_cost(&self.features[i], query, weights);
                    if cost < best_coarse_cost {
                        best_coarse_cost = cost;
                        best_coarse_idx = i;
                    }
                }

                // Local neighborhood (±2 samples) refinement.
                let start = best_coarse_idx.saturating_sub(2);
                let end = (best_coarse_idx + 2).min(n - 1);
                let mut best_idx = best_coarse_idx;
                let mut best_cost = best_coarse_cost;
                for (i, feat) in self
                    .features
                    .iter()
                    .enumerate()
                    .take(end + 1)
                    .skip(start)
                {
                    let cost = weighted_pose_cost(feat, query, weights);
                    if cost < best_cost {
                        best_cost = cost;
                        best_idx = i;
                    }
                }

                (self.features[best_idx].time_sec, best_cost)
            }
        }
    }
}

/// Deterministic cache of extracted [`BclipPoseFeatures`] keyed by
/// `(clip.header.clip_id_hash, skeleton_metrics_hash)` so distinct actor proportions
/// (e.g. 5'0" vs 6'5") never collide on cached features.
#[derive(Debug, Default)]
pub struct PoseFeatureCache {
    entries: BTreeMap<(u64, u64), BclipPoseFeatures>,
}

impl PoseFeatureCache {
    /// Create an empty pose-feature cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of cached `(clip, skeleton)` feature tables.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if the cache holds no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Remove all cached feature tables.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Return cached features for `(clip, skel)`, extracting and storing them on first access.
    pub fn get_or_build(&mut self, clip: &Bclip, skel: SkeletonMetrics) -> &BclipPoseFeatures {
        let key = (clip.header.clip_id_hash, skeleton_metrics_cache_key(skel));
        self.entries
            .entry(key)
            .or_insert_with(|| BclipPoseFeatures::extract_from_bclip(clip, skel))
    }
}

fn skeleton_metrics_cache_key(skel: SkeletonMetrics) -> u64 {
    if skel.hash != 0 {
        return skel.hash;
    }
    let dims = [
        skel.pelvis_height_mm,
        skel.shoulder_height_mm,
        skel.arm_span_mm,
        skel.upper_leg_mm,
        skel.lower_leg_mm,
        skel.heel_offset_mm,
    ];
    let mut h: u64 = 0xcbf29ce484222325;
    for v in dims {
        for b in v.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x00000100000001b3);
        }
    }
    h
}

fn find_bone_transform(world_bones: &[(u16, TransformPod)], bone_id: u16) -> Option<TransformPod> {
    world_bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
}

fn extract_local_sample(
    world_bones: &[(u16, TransformPod)],
    root: TransformPod,
    time_sec: f32,
    normalized_phase: f32,
) -> LocalPoseSample {
    let root_pos = sanitize_vec3(root.position_vec3());
    let root_rot = root.rotation_quat();
    let pelvis_tf = find_bone_transform(world_bones, SKEL_PELVIS).unwrap_or(root);
    let pelvis_world_pos = sanitize_vec3(pelvis_tf.position_vec3());
    let pelvis_world_rot = pelvis_tf.rotation_quat();
    let inv_pelvis_rot = pelvis_world_rot.inverse();

    let pelvis_height_m = sanitize_f32((root_rot.inverse() * (pelvis_world_pos - root_pos)).z);
    let project_bone = |bone_id: u16| -> Vec3 {
        let Some(tf) = find_bone_transform(world_bones, bone_id) else {
            return Vec3::ZERO;
        };
        let world_pos = sanitize_vec3(tf.position_vec3());
        sanitize_vec3(inv_pelvis_rot * (world_pos - pelvis_world_pos))
    };

    LocalPoseSample {
        time_sec: sanitize_f32(time_sec),
        normalized_phase: if normalized_phase.is_finite() {
            normalized_phase.clamp(0.0, 1.0)
        } else {
            0.0
        },
        pelvis_height_m,
        pelvis_world_pos,
        pelvis_world_rot,
        l_hand_pos: project_bone(SKEL_L_HAND),
        r_hand_pos: project_bone(SKEL_R_HAND),
        l_foot_pos: project_bone(SKEL_L_FOOT),
        r_foot_pos: project_bone(SKEL_R_FOOT),
        head_pos: project_bone(SKEL_HEAD),
    }
}

fn weighted_pose_cost(
    candidate: &PoseFeature,
    query: &PoseFeature,
    weights: &PoseMatchWeights,
) -> f32 {
    let dh = sanitize_f32(candidate.pelvis_height_m) - sanitize_f32(query.pelvis_height_m);
    let dp = circular_phase_distance(candidate.normalized_phase, query.normalized_phase);
    let rot_cost = quat_geodesic_cost(candidate.pelvis_rot, query.pelvis_rot);
    let contact_diff = (candidate.active_contact_mask ^ query.active_contact_mask).count_ones() as f32;

    sanitize_weight(weights.pelvis_height) * (dh * dh)
        + sanitize_weight(weights.pelvis_vel)
            * vec3_sq_dist(candidate.pelvis_vel_local, query.pelvis_vel_local)
        + sanitize_weight(weights.hand_pos)
            * (vec3_sq_dist(candidate.l_hand_pos, query.l_hand_pos)
                + vec3_sq_dist(candidate.r_hand_pos, query.r_hand_pos))
        + sanitize_weight(weights.hand_vel)
            * (vec3_sq_dist(candidate.l_hand_vel, query.l_hand_vel)
                + vec3_sq_dist(candidate.r_hand_vel, query.r_hand_vel))
        + sanitize_weight(weights.foot_pos)
            * (vec3_sq_dist(candidate.l_foot_pos, query.l_foot_pos)
                + vec3_sq_dist(candidate.r_foot_pos, query.r_foot_pos))
        + sanitize_weight(weights.foot_vel)
            * (vec3_sq_dist(candidate.l_foot_vel, query.l_foot_vel)
                + vec3_sq_dist(candidate.r_foot_vel, query.r_foot_vel))
        + sanitize_weight(weights.head_pos) * vec3_sq_dist(candidate.head_pos, query.head_pos)
        + sanitize_weight(weights.head_vel) * vec3_sq_dist(candidate.head_vel, query.head_vel)
        + sanitize_weight(weights.phase) * (dp * dp)
        + sanitize_weight(weights.pelvis_rot) * rot_cost
        + sanitize_weight(weights.contact_mismatch) * contact_diff
}

fn quat_geodesic_cost(a: [f32; 4], b: [f32; 4]) -> f32 {
    let qa = Quat::from_array([
        sanitize_f32(a[0]),
        sanitize_f32(a[1]),
        sanitize_f32(a[2]),
        sanitize_f32(a[3]),
    ]);
    let qb = Quat::from_array([
        sanitize_f32(b[0]),
        sanitize_f32(b[1]),
        sanitize_f32(b[2]),
        sanitize_f32(b[3]),
    ]);
    if qa.length_squared() <= 1e-8 || qb.length_squared() <= 1e-8 {
        return 0.0;
    }
    1.0 - qa.normalize().dot(qb.normalize()).abs().clamp(0.0, 1.0)
}

fn circular_phase_distance(a: f32, b: f32) -> f32 {
    let na = if a.is_finite() { a.rem_euclid(1.0) } else { 0.0 };
    let nb = if b.is_finite() { b.rem_euclid(1.0) } else { 0.0 };
    let d = (na - nb).abs();
    d.min(1.0 - d)
}

fn vec3_sq_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = sanitize_f32(a[0]) - sanitize_f32(b[0]);
    let dy = sanitize_f32(a[1]) - sanitize_f32(b[1]);
    let dz = sanitize_f32(a[2]) - sanitize_f32(b[2]);
    dx * dx + dy * dy + dz * dz
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn sanitize_weight(w: f32) -> f32 {
    if w.is_finite() && w > 0.0 {
        w
    } else {
        0.0
    }
}

fn sanitize_vec3(v: Vec3) -> Vec3 {
    Vec3::new(sanitize_f32(v.x), sanitize_f32(v.y), sanitize_f32(v.z))
}

#[derive(Debug, Clone)]
struct GenericLocalSample {
    time_sec: f32,
    normalized_phase: f32,
    root_height_m: f32,
    root_world_pos: Vec3,
    root_world_rot: Quat,
    bone_positions: Vec<(u16, Vec3)>,
}

impl GenericBclipPoseFeatures {
    /// Extract 30 Hz root-local pose features and finite-difference velocities from `clip`
    /// for an arbitrary [`RigProfile`] using `profile.feature_bone_ids`.
    pub fn extract_from_bclip_with_profile(clip: &Bclip, profile: &RigProfile) -> Self {
        let frames = clip.header.frame_count as usize;
        if frames == 0 {
            return Self {
                profile_id: profile.id.clone(),
                sample_hz: POSE_MATCH_SAMPLE_HZ,
                duration_sec: 0.0,
                features: Vec::new(),
            };
        }

        let fps = clip.header.fps.max(1) as f32;
        let looping = clip.header.flags.contains(BclipFlags::LOOPING);
        let additive = clip.header.flags.contains(BclipFlags::ADDITIVE);
        let raw_duration = if clip.header.duration_ms > 0 {
            clip.header.duration_ms as f32 / 1000.0
        } else if frames > 1 {
            if looping {
                frames as f32 / fps
            } else {
                (frames - 1) as f32 / fps
            }
        } else {
            0.0
        };
        let duration_sec = if raw_duration.is_finite() && raw_duration > 0.0 {
            raw_duration
        } else {
            0.0
        };

        let step_sec = 1.0 / POSE_MATCH_SAMPLE_HZ;
        let sample_times: Vec<f32> = if frames == 1 || duration_sec <= 0.0 {
            vec![0.0]
        } else if looping {
            let count = ((duration_sec * POSE_MATCH_SAMPLE_HZ).round() as usize).max(1);
            (0..count)
                .map(|i| (i as f32 * step_sec).min(duration_sec))
                .collect()
        } else {
            let count = ((duration_sec * POSE_MATCH_SAMPLE_HZ).floor() as usize + 1).max(1);
            (0..count)
                .map(|i| (i as f32 * step_sec).min(duration_sec))
                .collect()
        };

        let mut samples = Vec::with_capacity(sample_times.len());
        for &t in &sample_times {
            let sampled = clip.sample(t);
            let world_bones = solve_fk_with_profile(
                TransformPod::IDENTITY,
                profile,
                &[(&sampled.bone_poses, additive, 1.0)],
            );
            let root_tf = find_bone_transform(&world_bones, profile.root_bone_id)
                .unwrap_or(TransformPod::IDENTITY);
            let root_world_pos = sanitize_vec3(root_tf.position_vec3());
            let root_world_rot = if root_tf.rotation_quat().is_finite()
                && root_tf.rotation_quat().length_squared() > 1e-12
            {
                root_tf.rotation_quat().normalize()
            } else {
                Quat::IDENTITY
            };
            let inv_root_rot = root_world_rot.inverse();
            let root_height_m = sanitize_f32(root_world_pos.z);

            let mut bone_positions = Vec::with_capacity(profile.feature_bone_ids.len());
            for &bid in &profile.feature_bone_ids {
                let local_p = if let Some(tf) = find_bone_transform(&world_bones, bid) {
                    let wp = sanitize_vec3(tf.position_vec3());
                    sanitize_vec3(inv_root_rot * (wp - root_world_pos))
                } else {
                    Vec3::ZERO
                };
                bone_positions.push((bid, local_p));
            }

            samples.push(GenericLocalSample {
                time_sec: sanitize_f32(t),
                normalized_phase: if sampled.normalized_phase.is_finite() {
                    sampled.normalized_phase.clamp(0.0, 1.0)
                } else {
                    0.0
                },
                root_height_m,
                root_world_pos,
                root_world_rot,
                bone_positions,
            });
        }

        let n = samples.len();
        let mut features = Vec::with_capacity(n);
        for i in 0..n {
            let curr = &samples[i];
            let (root_vel_local, bone_velocities) = if n <= 1 {
                (
                    Vec3::ZERO,
                    curr.bone_positions
                        .iter()
                        .map(|&(bid, _)| (bid, [0.0; 3]))
                        .collect(),
                )
            } else {
                let (prev, next, dt) = if looping {
                    let prev_idx = if i == 0 { n - 1 } else { i - 1 };
                    let next_idx = if i + 1 == n { 0 } else { i + 1 };
                    (&samples[prev_idx], &samples[next_idx], (2.0 * step_sec).max(1e-6))
                } else {
                    let prev_idx = i.saturating_sub(1);
                    let next_idx = (i + 1).min(n - 1);
                    let p = &samples[prev_idx];
                    let nx = &samples[next_idx];
                    (p, nx, (nx.time_sec - p.time_sec).max(1e-6))
                };
                let inv_dt = 1.0 / dt;
                let root_world_vel = (next.root_world_pos - prev.root_world_pos) * inv_dt;
                let root_vel = sanitize_vec3(curr.root_world_rot.inverse() * root_world_vel);
                let bvels = curr
                    .bone_positions
                    .iter()
                    .enumerate()
                    .map(|(bi, &(bid, _))| {
                        let np = next.bone_positions[bi].1;
                        let pp = prev.bone_positions[bi].1;
                        (bid, sanitize_vec3((np - pp) * inv_dt).to_array())
                    })
                    .collect();
                (root_vel, bvels)
            };

            features.push(GenericPoseFeature {
                time_sec: curr.time_sec,
                normalized_phase: curr.normalized_phase,
                root_height_m: curr.root_height_m,
                root_vel_local: root_vel_local.to_array(),
                bone_positions: curr
                    .bone_positions
                    .iter()
                    .map(|&(bid, p)| (bid, p.to_array()))
                    .collect(),
                bone_velocities,
            });
        }

        Self {
            profile_id: profile.id.clone(),
            sample_hz: POSE_MATCH_SAMPLE_HZ,
            duration_sec,
            features,
        }
    }

    /// Find the best transition entry `(time_sec, cost)` for a [`GenericPoseFeature`] query.
    pub fn find_best_generic_frame(
        &self,
        query: &GenericPoseFeature,
        mode: EntryMatchMode,
    ) -> (f32, f32) {
        if self.features.is_empty() {
            return (0.0, 0.0);
        }
        match mode {
            EntryMatchMode::None => (0.0, 0.0),
            EntryMatchMode::MatchPhase => {
                let mut best_idx = 0usize;
                let mut best_dist = f32::INFINITY;
                for (i, feat) in self.features.iter().enumerate() {
                    let d = circular_phase_distance(feat.normalized_phase, query.normalized_phase);
                    if d < best_dist {
                        best_dist = d;
                        best_idx = i;
                    }
                }
                (self.features[best_idx].time_sec, best_dist * best_dist)
            }
            EntryMatchMode::BestPose => {
                let n = self.features.len();
                let stride = if n > 12 { 3 } else { 1 };
                let mut best_coarse_idx = 0usize;
                let mut best_coarse_cost = f32::INFINITY;
                for i in (0..n).step_by(stride) {
                    let cost = generic_pose_cost(&self.features[i], query);
                    if cost < best_coarse_cost {
                        best_coarse_cost = cost;
                        best_coarse_idx = i;
                    }
                }
                let start = best_coarse_idx.saturating_sub(stride);
                let end = (best_coarse_idx + stride).min(n - 1);
                let mut best_idx = best_coarse_idx;
                let mut best_cost = best_coarse_cost;
                for (i, feat) in self.features.iter().enumerate().take(end + 1).skip(start) {
                    let cost = generic_pose_cost(feat, query);
                    if cost < best_cost {
                        best_cost = cost;
                        best_idx = i;
                    }
                }
                (self.features[best_idx].time_sec, best_cost)
            }
        }
    }
}

/// Extract 30 Hz generic pose features from `clip` for an arbitrary [`RigProfile`].
pub fn extract_from_bclip_with_profile(
    clip: &Bclip,
    profile: &RigProfile,
) -> GenericBclipPoseFeatures {
    GenericBclipPoseFeatures::extract_from_bclip_with_profile(clip, profile)
}

/// Find the best transition entry `(time_sec, cost)` in `features` for `query`.
pub fn find_best_generic_frame(
    features: &GenericBclipPoseFeatures,
    query: &GenericPoseFeature,
    mode: EntryMatchMode,
) -> (f32, f32) {
    features.find_best_generic_frame(query, mode)
}

fn lookup_bone_vec3(list: &[(u16, [f32; 3])], bone_id: u16) -> Option<[f32; 3]> {
    list.iter()
        .find_map(|&(id, v)| (id == bone_id).then_some(v))
}

fn generic_pose_cost(candidate: &GenericPoseFeature, query: &GenericPoseFeature) -> f32 {
    let dh = sanitize_f32(candidate.root_height_m) - sanitize_f32(query.root_height_m);
    let dp = circular_phase_distance(candidate.normalized_phase, query.normalized_phase);
    let mut cost = 1.5 * (dh * dh)
        + 0.35 * vec3_sq_dist(candidate.root_vel_local, query.root_vel_local)
        + 0.1 * (dp * dp);

    for &(bid, c_pos) in &candidate.bone_positions {
        if let Some(q_pos) = lookup_bone_vec3(&query.bone_positions, bid) {
            cost += 1.2 * vec3_sq_dist(c_pos, q_pos);
        }
    }
    for &(bid, c_vel) in &candidate.bone_velocities {
        if let Some(q_vel) = lookup_bone_vec3(&query.bone_velocities, bid) {
            cost += 0.25 * vec3_sq_dist(c_vel, q_vel);
        }
    }
    if cost.is_finite() {
        cost
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bclip::{BclipHeader, BclipTrack};
    use backlot_bridge::bones::{SKEL_L_UPPER_ARM, SKEL_R_UPPER_ARM};

    fn make_test_clip(frames: u32, fps: u16, looping: bool) -> Bclip {
        let mut r_arm_rots = Vec::with_capacity(frames as usize);
        let mut l_arm_rots = Vec::with_capacity(frames as usize);
        for i in 0..frames {
            let phase = if frames > 1 {
                i as f32 / frames as f32
            } else {
                0.0
            };
            let angle = phase * std::f32::consts::TAU;
            r_arm_rots.push(Quat::from_rotation_x(angle * 0.6).to_array());
            l_arm_rots.push(Quat::from_rotation_y(-angle * 0.4).to_array());
        }

        let flags = if looping {
            BclipFlags::LOOPING
        } else {
            BclipFlags::empty()
        };
        let duration_ms = if frames > 1 {
            let denom = fps.max(1) as f32;
            let dur_sec = if looping {
                frames as f32 / denom
            } else {
                (frames - 1) as f32 / denom
            };
            (dur_sec * 1000.0).round() as u32
        } else {
            0
        };

        Bclip {
            header: BclipHeader {
                version: 1,
                flags,
                fps,
                bone_count: if frames > 0 { 2 } else { 0 },
                frame_count: frames,
                marker_count: 0,
                reserved: 0,
                duration_ms,
                clip_id_hash: 0xDEAD_BEEF_CAFE_0001 + frames as u64,
            },
            tracks: if frames > 0 {
                vec![
                    BclipTrack {
                        bone_id: SKEL_R_UPPER_ARM,
                        translations: None,
                        rotations: Some(r_arm_rots),
                    },
                    BclipTrack {
                        bone_id: SKEL_L_UPPER_ARM,
                        translations: None,
                        rotations: Some(l_arm_rots),
                    },
                ]
            } else {
                Vec::new()
            },
            root_motion: None,
            markers: Vec::new(),
        }
    }

    #[test]
    fn entry_match_mode_conversions() {
        assert_eq!(EntryMatchMode::default(), EntryMatchMode::None);
        assert_eq!(EntryMatchMode::from_name("none"), Some(EntryMatchMode::None));
        assert_eq!(
            EntryMatchMode::from_name(" best_pose "),
            Some(EntryMatchMode::BestPose)
        );
        assert_eq!(
            EntryMatchMode::from_name("MATCH_PHASE"),
            Some(EntryMatchMode::MatchPhase)
        );
        assert_eq!(EntryMatchMode::from_name("unknown"), None);

        for mode in [
            EntryMatchMode::None,
            EntryMatchMode::BestPose,
            EntryMatchMode::MatchPhase,
        ] {
            assert_eq!(EntryMatchMode::from_u8(mode.as_u8()), Some(mode));
        }
        assert_eq!(EntryMatchMode::from_u8(99), None);
    }

    #[test]
    fn round_trip_exact_self_match() {
        let clip = make_test_clip(30, 30, true);
        let skel = SkeletonMetrics::preset_average();
        let extracted = BclipPoseFeatures::extract_from_bclip(&clip, skel);
        assert_eq!(extracted.features.len(), 30);

        let target_idx = 17;
        let query = extracted.features[target_idx].clone();
        let (matched_time, cost) = extracted.find_best_transition_frame(
            &query,
            EntryMatchMode::BestPose,
            &PoseMatchWeights::default(),
        );
        assert!(
            (matched_time - query.time_sec).abs() <= (1.0 / 30.0) + 1e-5,
            "expected time ~{}, got {}",
            query.time_sec,
            matched_time
        );
        assert!(cost < 1e-6, "expected ~0 cost, got {cost}");
    }

    #[test]
    fn match_phase_picks_closest_circular_phase() {
        let clip = make_test_clip(30, 30, true);
        let skel = SkeletonMetrics::preset_average();
        let extracted = BclipPoseFeatures::extract_from_bclip(&clip, skel);

        let mut query = extracted.features[0].clone();
        query.normalized_phase = 0.5;
        let (matched_time, dist) = extracted.find_best_transition_frame(
            &query,
            EntryMatchMode::MatchPhase,
            &PoseMatchWeights::default(),
        );
        assert!((matched_time - 0.5).abs() <= (1.0 / 30.0) + 1e-5);
        assert!(dist <= (1.0 / 30.0) + 1e-5);
    }

    #[test]
    fn mid_loop_transition_picks_closest_limb_pose_over_frame_zero() {
        let clip = make_test_clip(30, 30, true);
        let skel = SkeletonMetrics::preset_average();
        let extracted = BclipPoseFeatures::extract_from_bclip(&clip, skel);

        // Sample live bones mid-loop (around t = 0.5s) with zeroed phase/velocities so
        // limb positions alone must drive the match away from frame 0.
        let t_mid = 0.5;
        let sampled_mid = clip.sample(t_mid);
        let live_bones = solve_fk_world_bones_layered(
            TransformPod::IDENTITY,
            skel,
            &[(&sampled_mid.bone_poses, false, 1.0)],
        );
        let live_query = BclipPoseFeatures::extract_live_feature(
            &live_bones,
            None,
            TransformPod::IDENTITY,
            1.0 / 30.0,
            0.0,
        );
        let weights = PoseMatchWeights {
            phase: 0.0,
            hand_vel: 0.0,
            foot_vel: 0.0,
            head_vel: 0.0,
            pelvis_vel: 0.0,
            ..Default::default()
        };

        let (matched_time, _cost) =
            extracted.find_best_transition_frame(&live_query, EntryMatchMode::BestPose, &weights);
        assert!(
            (matched_time - t_mid).abs() <= (1.0 / 30.0) + 1e-5,
            "expected mid-loop match near {t_mid}s, got {matched_time}s"
        );
    }

    #[test]
    fn empty_and_single_frame_clip_edge_cases() {
        let skel = SkeletonMetrics::preset_average();
        let weights = PoseMatchWeights::default();

        let empty_clip = make_test_clip(0, 30, false);
        let empty_features = BclipPoseFeatures::extract_from_bclip(&empty_clip, skel);
        assert!(empty_features.features.is_empty());

        let one_clip = make_test_clip(1, 30, false);
        let one_features = BclipPoseFeatures::extract_from_bclip(&one_clip, skel);
        assert_eq!(one_features.features.len(), 1);
        assert_eq!(one_features.features[0].pelvis_vel_local, [0.0; 3]);

        let query = one_features.features[0].clone();
        assert_eq!(
            empty_features.find_best_transition_frame(&query, EntryMatchMode::BestPose, &weights),
            (0.0, 0.0)
        );
        assert_eq!(
            one_features.find_best_transition_frame(&query, EntryMatchMode::None, &weights),
            (0.0, 0.0)
        );
        let (t, cost) =
            one_features.find_best_transition_frame(&query, EntryMatchMode::BestPose, &weights);
        assert_eq!(t, 0.0);
        assert!(cost < 1e-6);

        let mut cache = PoseFeatureCache::new();
        let cached = cache.get_or_build(&one_clip, skel);
        assert_eq!(cached.features.len(), 1);
    }

    #[test]
    fn generic_profile_extract_and_find_best_frame_for_non_biped_creature() {
        let profile = RigProfile::custom(
            "quadruped_4",
            300,
            vec![300, 301, 302, 303],
            vec![-1, 0, 1, 2],
            vec![302, 303],
            vec![
                (300, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.9), Quat::IDENTITY)),
                (301, TransformPod::from_glam(Vec3::new(0.0, 0.4, 0.0), Quat::IDENTITY)),
                (302, TransformPod::from_glam(Vec3::new(0.0, 0.3, 0.0), Quat::IDENTITY)),
                (303, TransformPod::from_glam(Vec3::new(0.0, 0.25, 0.0), Quat::IDENTITY)),
            ],
        );

        let frames = 30u32;
        let mut r301 = Vec::with_capacity(frames as usize);
        let mut r302 = Vec::with_capacity(frames as usize);
        for i in 0..frames {
            let phase = i as f32 / frames as f32;
            let angle = phase * std::f32::consts::TAU;
            r301.push(Quat::from_rotation_x(angle * 0.5).to_array());
            r302.push(Quat::from_rotation_z((angle * 0.8).sin() * 0.4).to_array());
        }
        let clip = Bclip {
            header: BclipHeader {
                version: 1,
                flags: BclipFlags::LOOPING,
                fps: 30,
                bone_count: 2,
                frame_count: frames,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: 0x1234_5678,
            },
            tracks: vec![
                BclipTrack {
                    bone_id: 301,
                    translations: None,
                    rotations: Some(r301),
                },
                BclipTrack {
                    bone_id: 302,
                    translations: None,
                    rotations: Some(r302),
                },
            ],
            root_motion: None,
            markers: Vec::new(),
        };

        let table = extract_from_bclip_with_profile(&clip, &profile);
        assert_eq!(table.profile_id, "quadruped_4");
        assert!(!table.features.is_empty());
        assert_eq!(table.features[0].bone_positions.len(), 2);

        let mid = &table.features[table.features.len() / 2];
        let (matched_t, cost) = find_best_generic_frame(&table, mid, EntryMatchMode::BestPose);
        assert!(
            (matched_t - mid.time_sec).abs() < 0.05,
            "expected {}, got {matched_t}",
            mid.time_sec
        );
        assert!(cost < 1e-4, "expected near-zero self-match cost, got {cost}");
    }

    #[test]
    fn generic_pose_match_handles_nan_and_empty_clips() {
        let profile = RigProfile::custom(
            "prop_2",
            400,
            vec![400, 401],
            vec![-1, 0],
            vec![401],
            vec![
                (400, TransformPod::IDENTITY),
                (401, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.5), Quat::IDENTITY)),
            ],
        );

        let empty_clip = make_test_clip(0, 30, false);
        let empty_table = extract_from_bclip_with_profile(&empty_clip, &profile);
        assert!(empty_table.features.is_empty());

        let nan_query = GenericPoseFeature {
            time_sec: f32::NAN,
            normalized_phase: f32::INFINITY,
            root_height_m: f32::NAN,
            root_vel_local: [f32::NAN; 3],
            bone_positions: vec![(401, [f32::NAN, f32::INFINITY, 0.0])],
            bone_velocities: vec![(401, [f32::NEG_INFINITY; 3])],
        };
        assert_eq!(
            find_best_generic_frame(&empty_table, &nan_query, EntryMatchMode::BestPose),
            (0.0, 0.0)
        );

        let one_clip = make_test_clip(1, 30, false);
        let one_table = extract_from_bclip_with_profile(&one_clip, &profile);
        let (t, cost) = find_best_generic_frame(&one_table, &nan_query, EntryMatchMode::BestPose);
        assert!(t.is_finite());
        assert!(cost.is_finite());
    }

    #[test]
    fn pose_feature_cache_separates_5ft0_and_6ft5_skeletons_for_same_clip() {
        let clip = make_test_clip(30, 30, true);
        let short = SkeletonMetrics::preset_5ft0();
        let tall = SkeletonMetrics::preset_6ft5();
        let mut cache = PoseFeatureCache::new();

        let short_pelvis_h = cache.get_or_build(&clip, short).features[0].pelvis_height_m;
        let tall_pelvis_h = cache.get_or_build(&clip, tall).features[0].pelvis_height_m;

        assert_eq!(cache.len(), 2, "distinct skeletons must occupy separate cache entries");
        assert!(
            tall_pelvis_h - short_pelvis_h > 0.15,
            "6'5\" cached features must not return 5'0\" pelvis height: short={short_pelvis_h}, tall={tall_pelvis_h}"
        );

        // Re-fetching 5'0" hits existing cache entry without growing cache.
        let short_again = cache.get_or_build(&clip, short).features[0].pelvis_height_m;
        assert_eq!(cache.len(), 2);
        assert!((short_again - short_pelvis_h).abs() < 1e-6);
    }

    #[test]
    fn best_pose_scores_pelvis_orientation_antipodal_and_contact_mask() {
        let base_feat = PoseFeature {
            time_sec: 0.0,
            normalized_phase: 0.0,
            pelvis_height_m: 0.95,
            pelvis_vel_local: [0.0; 3],
            l_hand_pos: [0.25, -0.20, 0.15],
            l_hand_vel: [0.0; 3],
            r_hand_pos: [-0.25, -0.20, 0.15],
            r_hand_vel: [0.0; 3],
            l_foot_pos: [0.15, 0.0, -0.90],
            l_foot_vel: [0.0; 3],
            r_foot_pos: [-0.15, 0.0, -0.90],
            r_foot_vel: [0.0; 3],
            head_pos: [0.0, 0.0, 0.65],
            head_vel: [0.0; 3],
            pelvis_rot: Quat::IDENTITY.to_array(),
            active_contact_mask: CONTACT_BIT_L_HAND | CONTACT_BIT_R_HAND,
        };

        // 1. Antipodal invariance: q and -q have zero orientation cost.
        assert!(quat_geodesic_cost([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.0, -1.0]) < 1e-6);

        // 2. Identical limb positions, but candidate A is 180 deg flipped while candidate B matches orientation.
        let mut flipped = base_feat.clone();
        flipped.time_sec = 0.0;
        flipped.pelvis_rot = Quat::from_rotation_z(std::f32::consts::PI).to_array();

        let mut aligned = base_feat.clone();
        aligned.time_sec = 0.5;
        aligned.pelvis_rot = (-Quat::IDENTITY).to_array(); // antipodal equivalent

        let table = BclipPoseFeatures {
            sample_hz: POSE_MATCH_SAMPLE_HZ,
            duration_sec: 1.0,
            features: vec![flipped, aligned.clone()],
        };
        let weights = PoseMatchWeights::default();
        let (matched_t, cost) =
            table.find_best_transition_frame(&base_feat, EntryMatchMode::BestPose, &weights);
        assert!(
            (matched_t - 0.5).abs() < 1e-5,
            "expected orientation-matched candidate at 0.5s, got {matched_t}"
        );
        assert!(cost < 1e-5);

        // 3. Contact-compatibility scoring prefers frames keeping locked hand contacts.
        let mut broken_contact = base_feat.clone();
        broken_contact.time_sec = 0.2;
        broken_contact.active_contact_mask = 0;

        let mut kept_contact = base_feat.clone();
        kept_contact.time_sec = 0.8;
        kept_contact.active_contact_mask = CONTACT_BIT_L_HAND | CONTACT_BIT_R_HAND;

        let table_c = BclipPoseFeatures {
            sample_hz: POSE_MATCH_SAMPLE_HZ,
            duration_sec: 1.0,
            features: vec![broken_contact, kept_contact],
        };
        let (matched_c, cost_c) =
            table_c.find_best_transition_frame(&base_feat, EntryMatchMode::BestPose, &weights);
        assert!(
            (matched_c - 0.8).abs() < 1e-5,
            "expected contact-preserving frame at 0.8s, got {matched_c}"
        );
        assert!(cost_c < 1e-5);
    }
}
