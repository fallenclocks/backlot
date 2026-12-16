//! Critically damped spring inertialization for smooth pose transitions.
//!
//! Operates in canonical `z_up_rh` (`-Y` forward, `+Z` up, `+X` left, `-X` right)
//! using parent-local `BonePoseOverride` transforms and deterministic `BTreeMap` state.

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::types::{ActorStateFlags, BonePoseOverride, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};

use crate::rig_profile::RigProfile;

const DEFAULT_HALF_LIFE_SEC: f32 = 0.15;
const MIN_HALF_LIFE_SEC: f32 = 1e-6;
const CONVERGENCE_EPS: f32 = 1e-4;
/// Default angular-velocity cap (rad/s, `~572.96 deg/s < 600 deg/s`) enforced by the
/// dead-blend discontinuity guard when a quaternion jump exceeds `90 deg`.
pub const DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC: f32 = 10.0;
/// Quaternion discontinuity angle threshold (`90 deg`) engaging dead-blend velocity guarding.
pub const DEAD_BLEND_JUMP_THRESHOLD_RAD: f32 = std::f32::consts::FRAC_PI_2;

/// Configuration for spring-based pose inertialization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InertializeConfig {
    /// Time in seconds for the critically damped spring offset to decay by half.
    pub half_life_sec: f32,
    /// Maximum bone angular velocity (rad/s) enforced by the dead-blend discontinuity guard
    /// when a quaternion jump exceeds `90 deg` (default `10.0 rad/s`).
    pub max_angular_vel_rad_per_sec: f32,
}

impl Default for InertializeConfig {
    fn default() -> Self {
        Self {
            half_life_sec: DEFAULT_HALF_LIFE_SEC,
            max_angular_vel_rad_per_sec: DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC,
        }
    }
}

/// Per-bone spring offset and velocity tracking state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InertializeBoneState {
    pub pos_offset: Vec3,
    pub pos_vel: Vec3,
    pub rot_offset: Vec3,
    pub rot_vel: Vec3,
    pub last_pos: Vec3,
    pub last_rot: Quat,
    pub last_pos_vel: Vec3,
    pub last_ang_vel: Vec3,
    pub has_last_pos: bool,
    /// `true` while the `> 90 deg` dead-blend & angular-velocity discontinuity guard is active.
    pub dead_blend_active: bool,
    /// Velocity-safe half-life (seconds) computed for the active dead-blend transition.
    pub dead_blend_half_life_sec: f32,
    /// `true` when this bone dropped out of the active target pose and is releasing via weight decay.
    pub dropped: bool,
    /// Remaining override weight (`1.0 -> 0.0`) while `dropped == true`.
    pub drop_weight: f32,
}

impl Default for InertializeBoneState {
    fn default() -> Self {
        Self {
            pos_offset: Vec3::ZERO,
            pos_vel: Vec3::ZERO,
            rot_offset: Vec3::ZERO,
            rot_vel: Vec3::ZERO,
            last_pos: Vec3::ZERO,
            last_rot: Quat::IDENTITY,
            last_pos_vel: Vec3::ZERO,
            last_ang_vel: Vec3::ZERO,
            has_last_pos: false,
            dead_blend_active: false,
            dead_blend_half_life_sec: 0.0,
            dropped: false,
            drop_weight: 1.0,
        }
    }
}

/// Exact critically damped spring decay toward zero over `dt` seconds.
///
/// Returns `(x, v)` when `dt <= 0.0` (for finite inputs), or `(0.0, 0.0)` when
/// `half_life_sec <= 1e-6` or any input is non-finite.
pub fn damper_exact(x: f32, v: f32, half_life_sec: f32, dt: f32) -> (f32, f32) {
    if !x.is_finite() || !v.is_finite() || !half_life_sec.is_finite() || !dt.is_finite() {
        return (0.0, 0.0);
    }
    if dt <= 0.0 {
        return (x, v);
    }
    if half_life_sec <= MIN_HALF_LIFE_SEC {
        return (0.0, 0.0);
    }

    let y = (4.0 * std::f32::consts::LN_2) / half_life_sec;
    let eydt = (-y * dt).exp();
    let j1 = v + x * y;
    let new_x = eydt * (x + j1 * dt);
    let new_v = eydt * (v - j1 * y * dt);

    if new_x.is_finite() && new_v.is_finite() {
        (new_x, new_v)
    } else {
        (0.0, 0.0)
    }
}

/// Component-wise exact critically damped spring decay for a 3D vector.
pub fn damper_exact_vec3(x: Vec3, v: Vec3, half_life_sec: f32, dt: f32) -> (Vec3, Vec3) {
    let (nx, nvx) = damper_exact(x.x, v.x, half_life_sec, dt);
    let (ny, nvy) = damper_exact(x.y, v.y, half_life_sec, dt);
    let (nz, nvz) = damper_exact(x.z, v.z, half_life_sec, dt);
    (Vec3::new(nx, ny, nz), Vec3::new(nvx, nvy, nvz))
}

/// Convert a quaternion to its shortest-arc scaled-axis rotation vector (in radians).
///
/// Normalizes `q`, canonicalizes `q.w < 0.0` to `-q` for the shortest path across
/// quaternion double-cover, and guards against zero or non-finite inputs.
pub fn quat_to_scaled_axis(q: Quat) -> Vec3 {
    if !q.is_finite() || q.length_squared() <= 1e-12 {
        return Vec3::ZERO;
    }
    let mut qn = q.normalize();
    if qn.w < 0.0 {
        qn = -qn;
    }
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let v_len = v.length();
    if v_len <= 1e-7 {
        return 2.0 * v;
    }
    let half_angle = v_len.atan2(qn.w);
    let angle = 2.0 * half_angle;
    let scaled = v * (angle / v_len);
    if scaled.is_finite() {
        scaled
    } else {
        Vec3::ZERO
    }
}

/// Convert a scaled-axis rotation vector (in radians) to a unit quaternion via the exact `exp` map.
///
/// Handles tiny, zero, and non-finite vectors cleanly.
pub fn scaled_axis_to_quat(v: Vec3) -> Quat {
    if !v.is_finite() {
        return Quat::IDENTITY;
    }
    let angle = v.length();
    if angle <= 1e-7 {
        let q = Quat::from_xyzw(0.5 * v.x, 0.5 * v.y, 0.5 * v.z, 1.0);
        return if q.is_finite() && q.length_squared() > 1e-12 {
            q.normalize()
        } else {
            Quat::IDENTITY
        };
    }
    let half_angle = 0.5 * angle;
    let (s, c) = half_angle.sin_cos();
    let scale = s / angle;
    let q = Quat::from_xyzw(v.x * scale, v.y * scale, v.z * scale, c);
    if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Stateful per-actor critically damped spring inertializer with angular-velocity & dead-blend
/// discontinuity guard for `> 90 deg` quaternion jumps.
#[derive(Debug, Clone)]
pub struct ActorInertializer {
    states: BTreeMap<u16, InertializeBoneState>,
    half_life_sec: f32,
    max_angular_vel_rad_per_sec: f32,
    active: bool,
    shared_entry: bool,
}

impl Default for ActorInertializer {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            half_life_sec: DEFAULT_HALF_LIFE_SEC,
            max_angular_vel_rad_per_sec: DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC,
            active: false,
            shared_entry: false,
        }
    }
}

impl ActorInertializer {
    /// Construct an [`ActorInertializer`] from an explicit [`InertializeConfig`].
    pub fn with_config(config: InertializeConfig) -> Self {
        Self {
            states: BTreeMap::new(),
            half_life_sec: sanitize_half_life(config.half_life_sec),
            max_angular_vel_rad_per_sec: sanitize_max_ang_vel(config.max_angular_vel_rad_per_sec),
            active: false,
            shared_entry: false,
        }
    }

    /// Returns `true` while any bone offset or velocity remains above convergence threshold.
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub(crate) fn is_shared_entry(&self) -> bool {
        self.shared_entry
    }

    /// Release entry corrections as the last pose offsets settle. A residual
    /// velocity alone must never keep a contact correction latched.
    pub(crate) fn entry_weight(&self) -> f32 {
        if !self.shared_entry { return 0.0 }
        let residual = self.states.values().fold(0.0_f32, |peak, state| {
            peak.max((state.pos_offset.length() - CONVERGENCE_EPS) / 0.04)
                .max((state.rot_offset.length() - CONVERGENCE_EPS) / 0.16)
        });
        crate::bclip::smootherstep01(residual)
    }

    /// Configured spring half-life in seconds.
    pub fn half_life_sec(&self) -> f32 {
        self.half_life_sec
    }

    /// Configured maximum bone angular velocity cap (rad/s) enforced on `> 90 deg` jumps.
    pub fn max_angular_vel_rad_per_sec(&self) -> f32 {
        self.max_angular_vel_rad_per_sec
    }

    /// Override the angular-velocity cap (rad/s) enforced by the `> 90 deg` dead-blend guard.
    pub fn set_max_angular_vel_rad_per_sec(&mut self, max_angular_vel_rad_per_sec: f32) {
        self.max_angular_vel_rad_per_sec = sanitize_max_ang_vel(max_angular_vel_rad_per_sec);
    }

    /// Capture the pose and velocity discontinuity between `prev_pose` and `new_pose`
    /// (assuming zero initial target velocity on `new_pose`).
    pub fn capture_transition(
        &mut self,
        prev_pose: &[BonePoseOverride],
        new_pose: &[BonePoseOverride],
        half_life_sec: f32,
    ) {
        self.capture_transition_with_target_velocities(prev_pose, new_pose, &[], half_life_sec);
    }

    /// Capture a $C^1$-continuous transition by estimating `new_pose`'s initial linear & angular
    /// velocities from a lookahead sample `new_pose_next` taken `sample_dt` seconds later.
    pub fn capture_transition_with_next_sample(
        &mut self,
        prev_pose: &[BonePoseOverride],
        new_pose: &[BonePoseOverride],
        new_pose_next: &[BonePoseOverride],
        sample_dt: f32,
        half_life_sec: f32,
    ) {
        let mut target_vels = Vec::new();
        if sample_dt.is_finite() && sample_dt > 1e-6 {
            let mut next_map = BTreeMap::new();
            for ov in new_pose_next {
                next_map.insert(ov.bone_id, extract_override_opt(ov));
            }
            for ov in new_pose {
                let (p0_opt, r0_opt) = extract_override_opt(ov);
                if let Some(&(p1_opt, r1_opt)) = next_map.get(&ov.bone_id) {
                    let lin_vel = match (p0_opt, p1_opt) {
                        (Some(p0), Some(p1)) => sanitize_vec3((p1 - p0) / sample_dt),
                        _ => Vec3::ZERO,
                    };
                    let ang_vel = match (r0_opt, r1_opt) {
                        (Some(r0), Some(r1)) => {
                            let dq = sanitize_quat(r1 * r0.inverse());
                            sanitize_vec3(quat_to_scaled_axis(dq) / sample_dt)
                        }
                        _ => Vec3::ZERO,
                    };
                    target_vels.push((ov.bone_id, lin_vel.to_array(), ang_vel.to_array()));
                }
            }
        }
        self.capture_transition_with_target_velocities(
            prev_pose,
            new_pose,
            &target_vels,
            half_life_sec,
        );
    }

    /// Capture the pose and $C^1$ velocity discontinuity between `prev_pose` and `new_pose`,
    /// subtracting `new_velocities` `(bone_id, linear_vel_mps, angular_vel_rad_s)` so the
    /// combined output velocity `v_new + pos_vel` matches `v_prev` exactly at `t = 0`.
    ///
    /// When `prev_pose` or `new_pose` omits `local_translation` (`None`), translation is released
    /// cleanly instead of decaying toward `[0, 0, 0]` (preventing pelvis floor-collapse).
    pub fn capture_transition_with_target_velocities(
        &mut self,
        prev_pose: &[BonePoseOverride],
        new_pose: &[BonePoseOverride],
        new_velocities: &[(u16, [f32; 3], [f32; 3])],
        half_life_sec: f32,
    ) {
        self.shared_entry = false;
        self.half_life_sec = sanitize_half_life(half_life_sec);

        let mut prev_map = BTreeMap::new();
        for ov in prev_pose {
            prev_map.insert(ov.bone_id, extract_override_opt(ov));
        }

        let mut new_map = BTreeMap::new();
        for ov in new_pose {
            new_map.insert(ov.bone_id, extract_override_opt(ov));
        }

        let mut new_vel_map = BTreeMap::new();
        for &(bone_id, lin, ang) in new_velocities {
            new_vel_map.insert(
                bone_id,
                (
                    sanitize_vec3(Vec3::from_array(lin)),
                    sanitize_vec3(Vec3::from_array(ang)),
                ),
            );
        }

        let mut all_bones = BTreeSet::new();
        all_bones.extend(prev_map.keys().copied());
        all_bones.extend(new_map.keys().copied());

        for bone_id in all_bones {
            let (prev_pos_opt, prev_rot_opt) = prev_map
                .get(&bone_id)
                .copied()
                .unwrap_or((None, None));
            let (new_pos_opt, new_rot_opt) = new_map
                .get(&bone_id)
                .copied()
                .unwrap_or((None, None));

            let (prev_pos_vel, prev_ang_vel, prev_had_pos) = self
                .states
                .get(&bone_id)
                .map(|s| (s.last_pos_vel, s.last_ang_vel, s.has_last_pos))
                .unwrap_or((Vec3::ZERO, Vec3::ZERO, false));
            let (new_pos_vel, new_ang_vel) = new_vel_map
                .get(&bone_id)
                .copied()
                .unwrap_or((Vec3::ZERO, Vec3::ZERO));

            // Only inertialize translation when BOTH outgoing and incoming poses specify an
            // explicit `local_translation`. If incoming omits translation (`None`), decaying
            // toward `[0, 0, 0]` would collapse bones (e.g. `SKEL_Pelvis`) into the floor.
            let (pos_offset, pos_vel, last_pos, last_pos_vel, has_last_pos) =
                match (prev_pos_opt, new_pos_opt) {
                    (Some(p_prev), Some(p_new)) => {
                        let v_prev = if prev_had_pos { prev_pos_vel } else { Vec3::ZERO };
                        (
                            sanitize_vec3(p_prev - p_new),
                            sanitize_vec3(v_prev - new_pos_vel),
                            p_prev,
                            sanitize_vec3(v_prev),
                            true,
                        )
                    }
                    (None, Some(p_new)) => (Vec3::ZERO, Vec3::ZERO, p_new, Vec3::ZERO, true),
                    _ => (Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, false),
                };

            let prev_rot = prev_rot_opt.unwrap_or(Quat::IDENTITY);
            let new_rot = new_rot_opt.unwrap_or(Quat::IDENTITY);
            let rot_offset = quat_to_scaled_axis(prev_rot * new_rot.inverse());
            let jump_angle_rad = rot_offset.length();
            let (rot_vel, dead_blend_active, dead_blend_half_life_sec) =
                if jump_angle_rad > DEAD_BLEND_JUMP_THRESHOLD_RAD {
                    // Dead-blend discontinuity guard: drop volatile pre-jump spin and stretch
                    // spring half-life so peak angular speed stays strictly <= max_angular_vel.
                    (
                        Vec3::ZERO,
                        true,
                        dead_blend_safe_half_life(
                            jump_angle_rad,
                            self.half_life_sec,
                            self.max_angular_vel_rad_per_sec,
                        ),
                    )
                } else {
                    (prev_ang_vel - new_ang_vel, false, 0.0)
                };

            self.states.insert(
                bone_id,
                InertializeBoneState {
                    pos_offset: sanitize_vec3(pos_offset),
                    pos_vel: sanitize_vec3(pos_vel),
                    rot_offset: sanitize_vec3(rot_offset),
                    rot_vel: sanitize_vec3(rot_vel),
                    last_pos,
                    last_rot: prev_rot,
                    last_pos_vel,
                    last_ang_vel: sanitize_vec3(prev_ang_vel),
                    has_last_pos,
                    dead_blend_active,
                    dead_blend_half_life_sec,
                    dropped: false,
                    drop_weight: 1.0,
                },
            );
        }

        self.active = true;
    }

    /// Convert live world-space `TransformPod` bones into parent-local transforms using
    /// `BIPED_V1_PARENTS` and `default_biped_local_bones(skel)` for missing parents, then
    /// capture the entry discontinuity against `new_pose`.
    pub fn capture_from_world_bones(
        &mut self,
        live_world_bones: &[(u16, TransformPod)],
        root: TransformPod,
        skel: SkeletonMetrics,
        new_pose: &[BonePoseOverride],
        half_life_sec: f32,
    ) {
        let profile = RigProfile::biped_v1(skel);
        self.capture_from_world_bones_with_profile(
            live_world_bones,
            root,
            &profile,
            new_pose,
            half_life_sec,
        );
    }

    /// Convert live world-space `TransformPod` bones into parent-local transforms using
    /// an arbitrary [`RigProfile`] and its `rest_local_bones` for missing parents, then
    /// capture the entry discontinuity against `new_pose`.
    pub fn capture_from_world_bones_with_profile(
        &mut self,
        live_world_bones: &[(u16, TransformPod)],
        root: TransformPod,
        profile: &RigProfile,
        new_pose: &[BonePoseOverride],
        half_life_sec: f32,
    ) {
        let prev = Self::world_pose(live_world_bones, root, profile, new_pose);
        self.capture_transition(&prev, new_pose, half_life_sec);
    }

    /// Prior local layers and live skeletons are the two shared-entry sources.
    /// Later dead blends can restart the spring but cannot acquire entry authority.
    pub(crate) fn capture_shared_transition(
        &mut self,
        prev: &[BonePoseOverride],
        target: &[BonePoseOverride],
        next: &[BonePoseOverride],
        dt: f32,
        half_life: f32,
    ) {
        self.capture_transition_with_next_sample(prev, target, next, dt, half_life);
        self.shared_entry = true;
    }

    /// Only hanging-arm FK snapshots need conversion to the shared take's T-pose basis.
    /// Native sampling already used the prealigned retarget rotations.
    pub(crate) fn capture_shared_entry(
        &mut self,
        live: &[(u16, TransformPod)],
        root: TransformPod,
        skel: SkeletonMetrics,
        flags: ActorStateFlags,
        target: &[BonePoseOverride],
        half_life_sec: f32,
    ) {
        use backlot_bridge::bones::*;
        if flags.contains(ActorStateFlags::BONES_CANONICAL_ROTATIONS) {
            self.capture_from_world_bones(live, root, skel, target, half_life_sec);
            self.shared_entry = true;
            return;
        }
        let profile = RigProfile::biped_v1(skel);
        let mut prev = Self::world_pose(live, root, &profile, target);
        let [[_, lu, lf, lh], [_, ru, rf, rh]] = crate::rig_binding::ARMS;
        for (upper, lower, end, axis) in [
            (lu, lf, lh, Vec3::X),
            (ru, rf, rh, Vec3::NEG_X),
            (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT, Vec3::NEG_Z),
            (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT, Vec3::NEG_Z),
        ] {
            let basis = |id| profile.rest_local_bones.iter().find(|p| p.0 == id)
                .map_or(Quat::IDENTITY, |p| Quat::from_rotation_arc(axis, p.1.position_vec3().normalize()));
            let (a, b) = (basis(lower), basis(end));
            for (id, parent, child) in [(upper, Quat::IDENTITY, a), (lower, a, b), (end, b, Quat::IDENTITY)] {
                if let Some(q) = prev.iter_mut().find(|p| p.bone_id == id).and_then(|p| p.local_rotation.as_mut()) {
                    *q = (parent.conjugate() * Quat::from_array(*q) * child).normalize().to_array();
                }
            }
        }
        self.capture_transition(&prev, target, half_life_sec);
        self.shared_entry = true;
    }

    fn world_pose(
        live_world_bones: &[(u16, TransformPod)],
        root: TransformPod,
        profile: &RigProfile,
        new_pose: &[BonePoseOverride],
    ) -> Vec<BonePoseOverride> {
        let root_pos = sanitize_vec3(root.position_vec3());
        let root_rot = sanitize_quat(root.rotation_quat());

        let mut live_map = BTreeMap::new();
        for &(bone_id, tf) in live_world_bones {
            live_map.insert(
                bone_id,
                (sanitize_vec3(tf.position_vec3()), sanitize_quat(tf.rotation_quat())),
            );
        }

        let mut new_has_translation = BTreeMap::new();
        let mut new_pelvis_is_rest_relative = false;
        for ov in new_pose {
            new_has_translation.insert(ov.bone_id, ov.local_translation.is_some());
            if ov.bone_id == backlot_bridge::bones::SKEL_PELVIS {
                if let Some(t) = ov.local_translation {
                    if t[2].is_finite() && t[2] < 0.45 && t[2] > -1.20 {
                        new_pelvis_is_rest_relative = true;
                    }
                }
            }
        }

        let mut rest_map = BTreeMap::new();
        for &(bone_id, tf) in &profile.rest_local_bones {
            rest_map.insert(bone_id, tf);
        }

        // Resolve world transforms for every bone in `profile` (handling arbitrary parent order).
        let n = profile.bone_ids.len();
        let mut world_by_idx: Vec<Option<(Vec3, Quat)>> = vec![None; n];
        let mut visiting = vec![false; n];

        #[allow(clippy::too_many_arguments)]
        fn resolve_profile_world(
            idx: usize,
            profile: &RigProfile,
            live_map: &BTreeMap<u16, (Vec3, Quat)>,
            rest_map: &BTreeMap<u16, TransformPod>,
            root_pos: Vec3,
            root_rot: Quat,
            world_by_idx: &mut [Option<(Vec3, Quat)>],
            visiting: &mut [bool],
        ) -> (Vec3, Quat) {
            if let Some(cached) = world_by_idx[idx] {
                return cached;
            }
            let bone_id = profile.bone_ids[idx];
            if let Some(&live) = live_map.get(&bone_id) {
                world_by_idx[idx] = Some(live);
                return live;
            }
            let rest_tf = rest_map
                .get(&bone_id)
                .copied()
                .or_else(|| profile.rest_local_bones.get(idx).map(|&(_, tf)| tf))
                .unwrap_or(TransformPod::IDENTITY);
            let default_local_pos = sanitize_vec3(rest_tf.position_vec3());
            let default_local_rot = sanitize_quat(rest_tf.rotation_quat());

            let p_idx = profile.parent_indices.get(idx).copied().unwrap_or(-1);
            let (p_pos, p_rot) = if p_idx >= 0
                && (p_idx as usize) < profile.bone_ids.len()
                && (p_idx as usize) != idx
                && !visiting[idx]
            {
                visiting[idx] = true;
                let parent = resolve_profile_world(
                    p_idx as usize,
                    profile,
                    live_map,
                    rest_map,
                    root_pos,
                    root_rot,
                    world_by_idx,
                    visiting,
                );
                visiting[idx] = false;
                parent
            } else {
                (root_pos, root_rot)
            };

            let w_pos = sanitize_vec3(p_pos + p_rot * default_local_pos);
            let w_rot = sanitize_quat(p_rot * default_local_rot);
            world_by_idx[idx] = Some((w_pos, w_rot));
            (w_pos, w_rot)
        }

        for idx in 0..n {
            resolve_profile_world(
                idx,
                profile,
                &live_map,
                &rest_map,
                root_pos,
                root_rot,
                &mut world_by_idx,
                &mut visiting,
            );
        }

        let mut world_map: BTreeMap<u16, (Vec3, Quat)> = BTreeMap::new();
        let mut prev_overrides = Vec::with_capacity(n + live_map.len());

        for (idx, &bone_id) in profile.bone_ids.iter().enumerate() {
            let (w_pos, w_rot) = world_by_idx[idx].unwrap_or((root_pos, root_rot));
            world_map.insert(bone_id, (w_pos, w_rot));

            let p_idx = profile.parent_indices.get(idx).copied().unwrap_or(-1);
            let (p_pos, p_rot) = if p_idx >= 0 && (p_idx as usize) < n && (p_idx as usize) != idx {
                world_by_idx[p_idx as usize].unwrap_or((root_pos, root_rot))
            } else {
                (root_pos, root_rot)
            };

            let rest_tf = rest_map
                .get(&bone_id)
                .copied()
                .or_else(|| profile.rest_local_bones.get(idx).map(|&(_, tf)| tf))
                .unwrap_or(TransformPod::IDENTITY);
            let default_local_pos = sanitize_vec3(rest_tf.position_vec3());

            let (local_pos, local_rot) = if live_map.contains_key(&bone_id) {
                let lp = p_rot.inverse() * (w_pos - p_pos);
                let lr = sanitize_quat(p_rot.inverse() * w_rot);
                (sanitize_vec3(lp), lr)
            } else {
                (default_local_pos, sanitize_quat(rest_tf.rotation_quat()))
            };

            // Only seed inertialization for bones actually driven by `new_pose`. Otherwise
            // entering a partial/rootless `.bclip` from live gameplay would inject synthetic
            // overrides for un-driven bones (e.g. `SKEL_ROOT`), causing a 180° spin on entry.
            if !new_has_translation.contains_key(&bone_id) {
                continue;
            }

            let target_uses_translation = new_has_translation
                .get(&bone_id)
                .copied()
                .unwrap_or(false);
            let local_translation = if target_uses_translation {
                let adj_pos = if bone_id == backlot_bridge::bones::SKEL_PELVIS
                    && new_pelvis_is_rest_relative
                {
                    sanitize_vec3(local_pos - default_local_pos)
                } else {
                    local_pos
                };
                Some(adj_pos.to_array())
            } else {
                None
            };

            prev_overrides.push(BonePoseOverride {
                bone_id,
                local_translation,
                local_rotation: Some(local_rot.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }

        for (&bone_id, &(w_pos, w_rot)) in &live_map {
            if world_map.contains_key(&bone_id) || !new_has_translation.contains_key(&bone_id) {
                continue;
            }
            let local_pos = sanitize_vec3(root_rot.inverse() * (w_pos - root_pos));
            let local_rot = sanitize_quat(root_rot.inverse() * w_rot);
            let target_uses_translation = new_has_translation
                .get(&bone_id)
                .copied()
                .unwrap_or(false);
            prev_overrides.push(BonePoseOverride {
                bone_id,
                local_translation: if target_uses_translation {
                    Some(local_pos.to_array())
                } else {
                    None
                },
                local_rotation: Some(local_rot.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }

        prev_overrides
    }

    /// Advance spring decay by `dt` seconds and apply residual offsets onto `target_pose`.
    pub fn apply_and_advance(
        &mut self,
        target_pose: &[BonePoseOverride],
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        self.apply_with_upper_body_half_life(target_pose, dt, None)
    }

    /// Let reaching limbs settle more gradually than planted legs during paired entry.
    pub(crate) fn apply_with_upper_body_half_life(
        &mut self,
        target_pose: &[BonePoseOverride],
        dt: f32,
        upper_body: Option<f32>,
    ) -> Vec<BonePoseOverride> {
        use backlot_bridge::bones::*;
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let mut seen_bones = BTreeSet::new();
        let mut out = Vec::with_capacity(target_pose.len());

        for ov in target_pose {
            let half_life = match ov.bone_id {
                SKEL_L_FOREARM | SKEL_R_FOREARM
                | SKEL_SPINE0 | SKEL_SPINE1 | SKEL_SPINE2 | SKEL_SPINE3 | SKEL_NECK_1 | SKEL_HEAD
                | SKEL_L_CLAVICLE | SKEL_L_UPPER_ARM | SKEL_L_HAND
                | SKEL_R_CLAVICLE | SKEL_R_UPPER_ARM | SKEL_R_HAND =>
                    upper_body.unwrap_or(self.half_life_sec),
                _ => self.half_life_sec,
            };
            seen_bones.insert(ov.bone_id);
            let (target_pos_opt, target_rot_opt) = extract_override_opt(ov);
            let target_rot = target_rot_opt.unwrap_or(Quat::IDENTITY);
            let existed = self.states.contains_key(&ov.bone_id);
            let state = self.states.entry(ov.bone_id).or_default();
            state.dropped = false;
            state.drop_weight = 1.0;

            // Runtime loop-seam discontinuity guard: if an already-tracked bone's target jumps
            // by > 90 deg in a single frame without an explicit `capture_transition`, engage
            // dead-blend velocity guarding automatically to prevent > 600 deg/s flips.
            if existed && !self.active && safe_dt > 1e-6 {
                let jump_rad = state.last_rot.angle_between(target_rot);
                if jump_rad.is_finite() && jump_rad > DEAD_BLEND_JUMP_THRESHOLD_RAD {
                    state.rot_offset =
                        sanitize_vec3(quat_to_scaled_axis(state.last_rot * target_rot.inverse()));
                    state.rot_vel = Vec3::ZERO;
                    state.dead_blend_active = true;
                    state.dead_blend_half_life_sec = dead_blend_safe_half_life(
                        jump_rad,
                        half_life,
                        self.max_angular_vel_rad_per_sec,
                    );
                    self.active = true;
                }
            }

            let (out_pos_opt, out_rot) = if self.active {
                let mut rot_half_life = if state.dead_blend_active {
                    half_life.max(state.dead_blend_half_life_sec)
                } else {
                    half_life
                };
                // Synchronize SE(3) translation damping half-life with dead-blend rotation half-life
                // so effector translation and rotation do not drift apart during velocity-guarded blends.
                let (new_pos_off, new_pos_vel) = if target_pos_opt.is_some() {
                    damper_exact_vec3(
                        state.pos_offset,
                        state.pos_vel,
                        rot_half_life,
                        safe_dt,
                    )
                } else {
                    (Vec3::ZERO, Vec3::ZERO)
                };
                let (mut new_rot_off, mut new_rot_vel) = damper_exact_vec3(
                    state.rot_offset,
                    state.rot_vel,
                    rot_half_life,
                    safe_dt,
                );

                let blended_pos_opt =
                    target_pos_opt.map(|tp| sanitize_vec3(tp + new_pos_off));
                let mut blended_rot =
                    sanitize_quat(scaled_axis_to_quat(new_rot_off) * target_rot);

                // If a mid-transition target discontinuity would jump > 90 deg in one step,
                // escalate/re-arm dead-blend guard immediately regardless of prior active state.
                if existed && safe_dt > 1e-6 {
                    let step_rad = state.last_rot.angle_between(blended_rot);
                    if step_rad.is_finite() && step_rad > DEAD_BLEND_JUMP_THRESHOLD_RAD {
                        state.dead_blend_active = true;
                        let safe_hl = dead_blend_safe_half_life(
                            step_rad,
                            half_life,
                            self.max_angular_vel_rad_per_sec,
                        );
                        state.dead_blend_half_life_sec =
                            state.dead_blend_half_life_sec.max(safe_hl);
                        rot_half_life = half_life.max(state.dead_blend_half_life_sec);
                        new_rot_vel = Vec3::ZERO;
                    }
                }

                // Enforce hard angular-velocity cap whenever dead-blend guard is active so no
                // bone flip can exceed `max_angular_vel_rad_per_sec` even on moving targets.
                if state.dead_blend_active && safe_dt > 1e-6 {
                    let max_step_rad = self.max_angular_vel_rad_per_sec * safe_dt;
                    let step_angle = state.last_rot.angle_between(blended_rot);
                    if step_angle.is_finite() && step_angle > max_step_rad + 1e-6 {
                        let frac = (max_step_rad / step_angle).clamp(0.0, 1.0);
                        let mut dst = blended_rot;
                        if state.last_rot.dot(dst) < 0.0 {
                            dst = -dst;
                        }
                        blended_rot = sanitize_quat(state.last_rot.slerp(dst, frac));
                        new_rot_off =
                            sanitize_vec3(quat_to_scaled_axis(blended_rot * target_rot.inverse()));
                        new_rot_vel = clamp_dead_blend_vel_monotone(
                            new_rot_off,
                            new_rot_vel,
                            rot_half_life,
                            self.max_angular_vel_rad_per_sec,
                        );
                    }
                }

                if state.dead_blend_active {
                    new_rot_vel = clamp_dead_blend_vel_monotone(
                        new_rot_off,
                        new_rot_vel,
                        rot_half_life,
                        self.max_angular_vel_rad_per_sec,
                    );
                }

                state.pos_offset = new_pos_off;
                state.pos_vel = new_pos_vel;
                state.rot_offset = new_rot_off;
                state.rot_vel = new_rot_vel;

                let local_translation = blended_pos_opt.map(|p| p.to_array());
                let local_rotation =
                    if ov.local_rotation.is_some() || new_rot_off.length_squared() > 1e-12 {
                        Some(blended_rot.to_array())
                    } else {
                        None
                    };

                out.push(BonePoseOverride {
                    bone_id: ov.bone_id,
                    local_translation,
                    local_rotation,
                    local_scale: ov.local_scale,
                    weight: ov.weight,
                });

                (blended_pos_opt, blended_rot)
            } else {
                out.push(*ov);
                (target_pos_opt, target_rot)
            };

            update_bone_velocity(state, out_pos_opt, out_rot, safe_dt, existed);
        }

        if self.active {
            let extra_ids: Vec<u16> = self
                .states
                .keys()
                .copied()
                .filter(|id| !seen_bones.contains(id))
                .collect();

            for bone_id in extra_ids {
                if let Some(state) = self.states.get_mut(&bone_id) {
                    // Hold dropped bones at their last pose and smoothly decay override weight
                    // to `0.0` so partial layers hand back cleanly instead of snapping to identity.
                    state.dropped = true;
                    state.pos_offset = Vec3::ZERO;
                    state.pos_vel = Vec3::ZERO;
                    state.rot_offset = Vec3::ZERO;
                    state.rot_vel = Vec3::ZERO;
                    let rot_half_life = if state.dead_blend_active {
                        self.half_life_sec.max(state.dead_blend_half_life_sec)
                    } else {
                        self.half_life_sec
                    };
                    if safe_dt > 0.0 {
                        let decay_tau = (rot_half_life / std::f32::consts::LN_2).max(0.02);
                        state.drop_weight =
                            (state.drop_weight * (-safe_dt / decay_tau).exp()).clamp(0.0, 1.0);
                    }
                    let out_rot = sanitize_quat(state.last_rot);
                    update_bone_velocity(state, None, out_rot, safe_dt, true);

                    if state.drop_weight > 1e-3 {
                        out.push(BonePoseOverride {
                            bone_id,
                            local_translation: None,
                            local_rotation: Some(out_rot.to_array()),
                            local_scale: None,
                            weight: state.drop_weight,
                        });
                    } else {
                        state.drop_weight = 0.0;
                    }
                }
            }

            let any_active = self.states.values().any(|s| !is_state_converged(s));
            if !any_active {
                self.active = false;
                self.shared_entry = false;
                for state in self.states.values_mut() {
                    state.pos_offset = Vec3::ZERO;
                    state.pos_vel = Vec3::ZERO;
                    state.rot_offset = Vec3::ZERO;
                    state.rot_vel = Vec3::ZERO;
                    state.dead_blend_active = false;
                    state.dead_blend_half_life_sec = 0.0;
                }
            }
        }

        out
    }

    /// Return tracked per-bone velocities `(bone_id, linear_vel_mps, angular_vel_rad_s)` in
    /// deterministic `BTreeMap` order.
    pub fn tracked_bone_velocities(&self) -> Vec<(u16, [f32; 3], [f32; 3])> {
        self.states
            .iter()
            .map(|(&bone_id, state)| {
                (
                    bone_id,
                    state.last_pos_vel.to_array(),
                    state.last_ang_vel.to_array(),
                )
            })
            .collect()
    }
}

fn sanitize_half_life(half_life_sec: f32) -> f32 {
    if half_life_sec.is_finite() && half_life_sec > 0.0 {
        half_life_sec
    } else {
        DEFAULT_HALF_LIFE_SEC
    }
}

fn sanitize_max_ang_vel(max_angular_vel_rad_per_sec: f32) -> f32 {
    if max_angular_vel_rad_per_sec.is_finite() && max_angular_vel_rad_per_sec > 0.1 {
        max_angular_vel_rad_per_sec
    } else {
        DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC
    }
}

/// Compute velocity-safe half-life for a critically damped spring (`v0 = 0`) over `jump_angle_rad`
/// so peak speed `x0 * (4 * ln(2) / hl) / e` stays comfortably below `max_ang_vel`.
fn dead_blend_safe_half_life(jump_angle_rad: f32, base_half_life_sec: f32, max_ang_vel: f32) -> f32 {
    let base = sanitize_half_life(base_half_life_sec);
    let cap = sanitize_max_ang_vel(max_ang_vel);
    if !jump_angle_rad.is_finite() || jump_angle_rad <= 1e-4 {
        return base;
    }
    let hl_safe = (4.0 * std::f32::consts::LN_2 * jump_angle_rad) / (std::f32::consts::E * cap * 0.95);
    base.max(hl_safe)
}

/// Keep dead-blend spring velocity inside the strictly monotone non-overshooting envelope
/// (`|v_inward| <= y * |x|` and `|v| <= max_ang_vel`) after angular-velocity clamping.
fn clamp_dead_blend_vel_monotone(
    rot_offset: Vec3,
    rot_vel: Vec3,
    half_life_sec: f32,
    max_ang_vel: f32,
) -> Vec3 {
    let off_len = rot_offset.length();
    if !off_len.is_finite() || off_len <= 1e-6 {
        return Vec3::ZERO;
    }
    let y = (4.0 * std::f32::consts::LN_2) / sanitize_half_life(half_life_sec);
    let max_monotone_speed = (y * off_len * 0.95).min(sanitize_max_ang_vel(max_ang_vel));
    let u = rot_offset / off_len;
    let inward_speed = (-rot_vel.dot(u)).clamp(0.0, max_monotone_speed);
    sanitize_vec3(-u * inward_speed)
}

fn sanitize_vec3(v: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        Vec3::ZERO
    }
}

fn sanitize_quat(q: Quat) -> Quat {
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn extract_override_opt(ov: &BonePoseOverride) -> (Option<Vec3>, Option<Quat>) {
    let pos = ov
        .local_translation
        .map(Vec3::from_array)
        .map(sanitize_vec3);
    let rot = ov
        .local_rotation
        .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
        .map(sanitize_quat);
    (pos, rot)
}

fn update_bone_velocity(
    state: &mut InertializeBoneState,
    out_pos_opt: Option<Vec3>,
    out_rot: Quat,
    dt: f32,
    had_prior_sample: bool,
) {
    if had_prior_sample && dt > 1e-6 {
        if let Some(out_pos) = out_pos_opt {
            if state.has_last_pos {
                let lin_vel = (out_pos - state.last_pos) / dt;
                state.last_pos_vel = sanitize_vec3(lin_vel);
            } else {
                state.last_pos_vel = Vec3::ZERO;
            }
        } else {
            state.last_pos_vel = Vec3::ZERO;
        }
        let delta_rot = sanitize_quat(out_rot * state.last_rot.inverse());
        let ang_vel = quat_to_scaled_axis(delta_rot) / dt;
        state.last_ang_vel = sanitize_vec3(ang_vel);
    } else if !had_prior_sample {
        state.last_pos_vel = Vec3::ZERO;
        state.last_ang_vel = Vec3::ZERO;
    }
    if let Some(out_pos) = out_pos_opt {
        state.last_pos = out_pos;
        state.has_last_pos = true;
    } else {
        state.last_pos = Vec3::ZERO;
        state.has_last_pos = false;
    }
    state.last_rot = out_rot;
}

fn is_state_converged(state: &InertializeBoneState) -> bool {
    (!state.dropped || state.drop_weight <= 1e-3)
        && state.pos_offset.length() < CONVERGENCE_EPS
        && state.pos_vel.length() < CONVERGENCE_EPS
        && state.rot_offset.length() < CONVERGENCE_EPS
        && state.rot_vel.length() < CONVERGENCE_EPS
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::bones::{
        solve_fk_world_bones, SKEL_HEAD, SKEL_L_UPPER_ARM, SKEL_PELVIS, SKEL_SPINE2,
    };

    fn make_override(bone_id: u16, pos: Option<[f32; 3]>, rot: Quat) -> BonePoseOverride {
        BonePoseOverride {
            bone_id,
            local_translation: pos,
            local_rotation: Some(rot.to_array()),
            local_scale: None,
            weight: 1.0,
        }
    }

    #[test]
    fn c0_c1_continuity_at_dt_zero_after_step_jump() {
        let mut init = ActorInertializer::default();

        // Warm up velocity tracking across two frames.
        let dt = 1.0 / 60.0;
        let p0 = vec![make_override(
            SKEL_PELVIS,
            Some([0.0, 0.0, 0.90]),
            Quat::from_rotation_z(0.10),
        )];
        let p1 = vec![make_override(
            SKEL_PELVIS,
            Some([0.05, 0.0, 0.92]),
            Quat::from_rotation_z(0.20),
        )];
        init.apply_and_advance(&p0, dt);
        init.apply_and_advance(&p1, dt);

        let expected_vel = init.tracked_bone_velocities();
        assert_eq!(expected_vel.len(), 1);
        assert!((expected_vel[0].1[0] - 3.0).abs() < 1e-3);
        assert!((expected_vel[0].2[2] - 6.0).abs() < 1e-3);

        // Step jump to a completely different pose.
        let new_pose = vec![make_override(
            SKEL_PELVIS,
            Some([-0.40, 0.25, 0.50]),
            Quat::from_rotation_x(0.85),
        )];
        init.capture_transition(&p1, &new_pose, 0.15);
        assert!(init.is_active());

        // Evaluate at dt = 0.0: output must match prev_pose (p1) exactly.
        let out = init.apply_and_advance(&new_pose, 0.0);
        assert_eq!(out.len(), 1);
        let out_pos = Vec3::from_array(out[0].local_translation.unwrap());
        let p1_pos = Vec3::from_array(p1[0].local_translation.unwrap());
        assert!((out_pos - p1_pos).length() < 1e-5);

        let out_rot = Quat::from_array(out[0].local_rotation.unwrap());
        let p1_rot = Quat::from_array(p1[0].local_rotation.unwrap());
        assert!(out_rot.angle_between(p1_rot) < 1e-5);

        // Velocity at dt = 0.0 must also remain continuous (C1).
        let vel_after = init.tracked_bone_velocities();
        assert!((Vec3::from_array(vel_after[0].1) - Vec3::from_array(expected_vel[0].1)).length() < 1e-5);
        assert!((Vec3::from_array(vel_after[0].2) - Vec3::from_array(expected_vel[0].2)).length() < 1e-5);
    }

    #[test]
    fn monotonic_decay_under_one_percent_within_five_half_lives() {
        let half_life = 0.12;
        let mut init = ActorInertializer::default();
        let prev_pose = vec![make_override(
            SKEL_SPINE2,
            Some([1.0, -0.5, 0.25]),
            Quat::from_rotation_y(1.2),
        )];
        let target_pose = vec![make_override(
            SKEL_SPINE2,
            Some([0.0, 0.0, 0.0]),
            Quat::IDENTITY,
        )];

        init.capture_transition(&prev_pose, &target_pose, half_life);

        let initial_pos_err = Vec3::new(1.0, -0.5, 0.25).length();
        let initial_rot_err = 1.2_f32;
        let mut prev_pos_err = initial_pos_err;
        let mut prev_rot_err = initial_rot_err;

        let steps = 60;
        let dt = (5.0 * half_life) / steps as f32;
        for _ in 0..steps {
            let out = init.apply_and_advance(&target_pose, dt);
            let pos_err = Vec3::from_array(out[0].local_translation.unwrap()).length();
            let rot_err = Quat::from_array(out[0].local_rotation.unwrap()).angle_between(Quat::IDENTITY);
            assert!(pos_err <= prev_pos_err + 1e-5, "pos_err grew: {pos_err} > {prev_pos_err}");
            assert!(rot_err <= prev_rot_err + 1e-5, "rot_err grew: {rot_err} > {prev_rot_err}");
            prev_pos_err = pos_err;
            prev_rot_err = rot_err;
        }

        assert!(prev_pos_err < initial_pos_err * 0.01);
        assert!(prev_rot_err < initial_rot_err * 0.01);
    }

    #[test]
    fn timestep_invariance_across_30_60_120_hz() {
        let half_life = 0.15;
        let prev_pose = vec![make_override(
            SKEL_HEAD,
            Some([0.3, -0.2, 0.1]),
            Quat::from_euler(glam::EulerRot::XYZ, 0.4, -0.3, 0.5),
        )];
        let target_pose = vec![make_override(
            SKEL_HEAD,
            Some([0.0, 0.0, 0.0]),
            Quat::IDENTITY,
        )];

        let run_sim = |substeps: usize| -> (Vec3, Quat) {
            let mut init = ActorInertializer::default();
            init.capture_transition(&prev_pose, &target_pose, half_life);
            let dt = (1.0 / 30.0) / substeps as f32;
            let mut last = Vec::new();
            for _ in 0..substeps {
                last = init.apply_and_advance(&target_pose, dt);
            }
            (
                Vec3::from_array(last[0].local_translation.unwrap()),
                Quat::from_array(last[0].local_rotation.unwrap()),
            )
        };

        let (p30, r30) = run_sim(1);
        let (p60, r60) = run_sim(2);
        let (p120, r120) = run_sim(4);

        assert!((p30 - p60).length() < 1e-5);
        assert!((p60 - p120).length() < 1e-5);
        assert!(r30.angle_between(r60) < 1e-5);
        assert!(r60.angle_between(r120) < 1e-5);
    }

    #[test]
    fn shortest_arc_across_double_cover() {
        // Antipodal quaternion (-q) represents the exact same orientation (0 rad difference).
        let q = Quat::from_rotation_z(0.6).normalize();
        let neg_q = -q;
        let diff = quat_to_scaled_axis(q * neg_q.inverse());
        assert!(diff.length() < 1e-5, "expected zero shortest-arc, got {diff:?}");

        // 170 deg vs -170 deg (20 deg apart across +/-180 boundary).
        let prev_rot = Quat::from_rotation_z(170.0_f32.to_radians());
        let new_rot = Quat::from_rotation_z(-170.0_f32.to_radians());
        let mut init = ActorInertializer::default();
        init.capture_transition(
            &[make_override(SKEL_L_UPPER_ARM, None, prev_rot)],
            &[make_override(SKEL_L_UPPER_ARM, None, new_rot)],
            0.15,
        );

        let rot_offset = init.states.get(&SKEL_L_UPPER_ARM).unwrap().rot_offset;
        assert!(
            (rot_offset.length() - 20.0_f32.to_radians()).abs() < 1e-4,
            "expected 20 deg shortest arc, got {} deg",
            rot_offset.length().to_degrees()
        );
    }

    #[test]
    fn paired_entry_matching_canonical_arms_have_zero_rotation_offsets() {
        use backlot_bridge::bones::*;
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(0.7));
        let arms = [
            SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND,
            SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND,
        ];
        let target = arms.map(|id| make_override(id, None, Quat::IDENTITY));
        // Straight arms in a yawed T-pose inherit the actor's world rotation.
        let live = arms.map(|id| (id, root));
        let mut init = ActorInertializer::default();
        init.capture_shared_entry(
            &live, root, skel,
            ActorStateFlags::BONES_LIVE_WORLD_SPACE | ActorStateFlags::BONES_CANONICAL_ROTATIONS,
            &target, 0.19,
        );
        assert!(init.shared_entry);
        for id in arms {
            let offset = init.states[&id].rot_offset;
            assert!(offset.length() < 1e-5, "bone {id} offset {offset:?}");
        }
    }

    #[test]
    fn velocity_tracking_and_capture_from_world_bones() {
        let skel = SkeletonMetrics::from_measurements_mm(920, 1450, 1750, 420, 410, 80);
        let root = TransformPod::from_glam(Vec3::new(1.0, 2.0, 0.0), Quat::from_rotation_z(0.3));

        let live_local = vec![
            make_override(SKEL_PELVIS, None, Quat::from_rotation_x(0.25)),
            make_override(SKEL_SPINE2, None, Quat::from_rotation_y(-0.35)),
            make_override(SKEL_HEAD, None, Quat::from_rotation_z(0.45)),
        ];
        let mut world_bones = solve_fk_world_bones(root, skel, &live_local);
        // Drop a parent bone (SKEL_NECK_1 = 39317) to verify default_biped_local_bones fallback.
        world_bones.retain(|&(id, _)| id != 39317);

        let new_pose = vec![
            make_override(SKEL_PELVIS, None, Quat::IDENTITY),
            make_override(SKEL_SPINE2, None, Quat::IDENTITY),
            make_override(SKEL_HEAD, None, Quat::IDENTITY),
        ];

        let mut init = ActorInertializer::default();
        init.capture_from_world_bones(&world_bones, root, skel, &new_pose, 0.15);
        assert!(init.is_active());

        // At dt = 0.0, captured pelvis & spine2 rotations must match live_local.
        let out_t0 = init.apply_and_advance(&new_pose, 0.0);
        let pelvis_out = out_t0.iter().find(|o| o.bone_id == SKEL_PELVIS).unwrap();
        let pelvis_rot = Quat::from_array(pelvis_out.local_rotation.unwrap());
        assert!(pelvis_rot.angle_between(Quat::from_rotation_x(0.25)) < 1e-4);

        let spine_out = out_t0.iter().find(|o| o.bone_id == SKEL_SPINE2).unwrap();
        let spine_rot = Quat::from_array(spine_out.local_rotation.unwrap());
        assert!(spine_rot.angle_between(Quat::from_rotation_y(-0.35)) < 1e-4);

        // Advance until converged and verify deactivation.
        for _ in 0..120 {
            init.apply_and_advance(&new_pose, 1.0 / 60.0);
        }
        assert!(!init.is_active());
    }

    #[test]
    fn damper_and_axis_guards_handle_degenerate_inputs() {
        assert_eq!(damper_exact(1.0, 2.0, 0.15, 0.0), (1.0, 2.0));
        assert_eq!(damper_exact(1.0, 2.0, 0.15, -0.1), (1.0, 2.0));
        assert_eq!(damper_exact(1.0, 2.0, 0.0, 0.016), (0.0, 0.0));
        assert_eq!(damper_exact(f32::NAN, 0.0, 0.15, 0.016), (0.0, 0.0));
        assert_eq!(damper_exact(1.0, 0.0, f32::INFINITY, 0.016), (0.0, 0.0));

        assert_eq!(quat_to_scaled_axis(Quat::IDENTITY), Vec3::ZERO);
        assert_eq!(quat_to_scaled_axis(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0)), Vec3::ZERO);
        assert_eq!(scaled_axis_to_quat(Vec3::ZERO), Quat::IDENTITY);
        assert_eq!(scaled_axis_to_quat(Vec3::splat(f32::NAN)), Quat::IDENTITY);

        let v = Vec3::new(0.3, -0.4, 0.2);
        let roundtrip = quat_to_scaled_axis(scaled_axis_to_quat(v));
        assert!((roundtrip - v).length() < 1e-6);
    }

    #[test]
    fn variable_hitching_dt_and_nan_inf_remain_finite_and_converge() {
        let mut init = ActorInertializer::default();
        let prev = [make_override(
            SKEL_SPINE2,
            Some([0.2, -0.1, 0.05]),
            Quat::from_rotation_x(0.7),
        )];
        let target = [make_override(SKEL_SPINE2, Some([0.0, 0.0, 0.0]), Quat::IDENTITY)];

        init.capture_transition(&prev, &target, 0.15);
        // Simulate hitching frame times: tiny, huge, zero, NaN, Inf, negative.
        let dts = [0.001, 0.18, 0.0, f32::NAN, 0.05, f32::INFINITY, -0.02, 0.25, 0.016];
        for dt in dts {
            let out = init.apply_and_advance(&target, dt);
            for ov in out {
                if let Some(t) = ov.local_translation {
                    assert!(Vec3::from_array(t).is_finite());
                }
                if let Some(r) = ov.local_rotation {
                    assert!(Quat::from_array(r).is_finite());
                }
            }
        }
        // Advance steadily until converged.
        for _ in 0..80 {
            init.apply_and_advance(&target, 1.0 / 60.0);
        }
        assert!(!init.is_active());
    }

    #[test]
    fn non_biped_four_bone_creature_capture_from_world_bones_with_profile() {
        use crate::rig_profile::solve_fk_with_profile;

        let profile = RigProfile::custom(
            "creature_4",
            200,
            vec![200, 201, 202, 203],
            vec![-1, 0, 1, 2],
            vec![202, 203],
            vec![
                (200, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.8), Quat::IDENTITY)),
                (201, TransformPod::from_glam(Vec3::new(0.0, 0.3, 0.0), Quat::IDENTITY)),
                (202, TransformPod::from_glam(Vec3::new(0.0, 0.3, 0.0), Quat::IDENTITY)),
                (203, TransformPod::from_glam(Vec3::new(0.0, 0.2, 0.0), Quat::IDENTITY)),
            ],
        );

        let root = TransformPod::from_glam(Vec3::new(1.0, -1.0, 0.0), Quat::from_rotation_z(0.5));
        let live_local = [
            make_override(201, None, Quat::from_rotation_x(0.4)),
            make_override(203, None, Quat::from_rotation_z(-0.3)),
        ];
        let mut live_world = solve_fk_with_profile(root, &profile, &[(&live_local, false, 1.0)]);
        // Drop intermediate bone 202 to verify profile rest_local_bones fallback.
        live_world.retain(|&(id, _)| id != 202);

        let target = [
            make_override(201, None, Quat::IDENTITY),
            make_override(203, None, Quat::IDENTITY),
        ];

        let mut init = ActorInertializer::default();
        init.capture_from_world_bones_with_profile(&live_world, root, &profile, &target, 0.15);
        assert!(init.is_active());

        let out_t0 = init.apply_and_advance(&target, 0.0);
        let b201 = out_t0.iter().find(|o| o.bone_id == 201).unwrap();
        let r201 = Quat::from_array(b201.local_rotation.unwrap());
        assert!(r201.angle_between(Quat::from_rotation_x(0.4)) < 1e-4);

        for _ in 0..120 {
            init.apply_and_advance(&target, 1.0 / 60.0);
        }
        assert!(!init.is_active());
    }

    #[test]
    fn transition_from_translated_pelvis_to_rotation_only_clip_never_collapses_into_floor() {
        let mut init = ActorInertializer::default();
        let prev_pose = [make_override(
            SKEL_PELVIS,
            Some([0.0, 0.0, 0.95]),
            Quat::from_rotation_x(0.4),
        )];
        let rot_only_target = [make_override(SKEL_PELVIS, None, Quat::IDENTITY)];

        init.apply_and_advance(&prev_pose, 1.0 / 60.0);
        init.capture_transition(&prev_pose, &rot_only_target, 0.15);

        for _ in 0..30 {
            let out = init.apply_and_advance(&rot_only_target, 1.0 / 60.0);
            let pelvis = out.iter().find(|o| o.bone_id == SKEL_PELVIS).unwrap();
            assert_eq!(
                pelvis.local_translation, None,
                "rotation-only target must never emit a translation decaying toward [0,0,0]"
            );
            assert!(pelvis.local_rotation.is_some());
        }
        // Rotation still started continuously near 0.4 rad and decays cleanly.
        let mut init2 = ActorInertializer::default();
        init2.capture_transition(&prev_pose, &rot_only_target, 0.15);
        let t0 = init2.apply_and_advance(&rot_only_target, 0.0);
        let q0 = Quat::from_array(t0[0].local_rotation.unwrap());
        assert!(q0.angle_between(Quat::from_rotation_x(0.4)) < 1e-4);
        assert_eq!(t0[0].local_translation, None);
    }

    #[test]
    fn c1_subtracts_incoming_target_velocity_to_avoid_double_velocity_kick() {
        let dt = 1.0 / 60.0;
        let mut init = ActorInertializer::default();

        // Outgoing clip moves at +3.0 m/s along X.
        let p0 = [make_override(SKEL_PELVIS, Some([0.0, 0.0, 0.9]), Quat::IDENTITY)];
        let p1 = [make_override(
            SKEL_PELVIS,
            Some([3.0 * dt, 0.0, 0.9]),
            Quat::IDENTITY,
        )];
        init.apply_and_advance(&p0, dt);
        init.apply_and_advance(&p1, dt);

        // Incoming clip ALSO moves at +3.0 m/s along X (starting at x = 0.0).
        let new_t0 = [make_override(SKEL_PELVIS, Some([0.0, 0.0, 0.9]), Quat::IDENTITY)];
        let new_t1 = [make_override(
            SKEL_PELVIS,
            Some([3.0 * dt, 0.0, 0.9]),
            Quat::IDENTITY,
        )];
        init.capture_transition_with_next_sample(&p1, &new_t0, &new_t1, dt, 0.15);

        // `pos_vel` must be `v_prev - v_new == 0.0` (NOT `3.0` which would double velocity to `6.0`).
        let state = init.states.get(&SKEL_PELVIS).unwrap();
        assert!(
            state.pos_vel.length() < 1e-3,
            "expected zero relative velocity offset when v_prev == v_new, got {:?}",
            state.pos_vel
        );

        let out_t1 = init.apply_and_advance(&new_t1, dt);
        let x0 = p1[0].local_translation.unwrap()[0];
        let x1 = out_t1[0].local_translation.unwrap()[0];
        let observed_vel = (x1 - x0) / dt;
        assert!(
            observed_vel < 4.0 && observed_vel > 1.5,
            "expected smooth velocity near ~3.0 m/s (not 6.0 m/s kick), got {observed_vel:.3}"
        );
    }

    #[test]
    fn dead_blend_angular_velocity_guard_converges_165_deg_step_within_cap() {
        let dt = 1.0 / 60.0;
        let max_w = DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC; // 10.0 rad/s (~573 deg/s < 600 deg/s)

        // 1. Explicit 165 deg clip-transition step via `capture_transition` (with short half-life
        //    that would normally spike > 1200 deg/s without the guard).
        let mut init = ActorInertializer::with_config(InertializeConfig {
            half_life_sec: 0.10,
            max_angular_vel_rad_per_sec: max_w,
        });
        assert!((init.max_angular_vel_rad_per_sec() - 10.0).abs() < 1e-6);

        let start_rot = Quat::IDENTITY;
        let target_rot = Quat::from_rotation_z(165.0_f32.to_radians());
        let prev_pose = [make_override(SKEL_L_UPPER_ARM, None, start_rot)];
        let target_pose = [make_override(SKEL_L_UPPER_ARM, None, target_rot)];

        // Seed state + capture 165 deg discontinuity (> 90 deg threshold).
        init.apply_and_advance(&prev_pose, dt);
        init.capture_transition(&prev_pose, &target_pose, 0.10);
        assert!(init.is_active());
        assert!(
            init.states.get(&SKEL_L_UPPER_ARM).unwrap().dead_blend_active,
            "165 deg step must engage dead-blend guard"
        );

        let mut prev_out_rot = start_rot;
        let mut prev_err_rad = quat_to_scaled_axis(start_rot * target_rot.inverse()).length();
        let mut peak_ang_vel_rad_s = 0.0_f32;

        for frame in 0..180 {
            let out = init.apply_and_advance(&target_pose, dt);
            let cur_rot = Quat::from_array(out[0].local_rotation.unwrap()).normalize();
            let step_ang_vel = quat_to_scaled_axis(cur_rot * prev_out_rot.inverse()).length() / dt;
            peak_ang_vel_rad_s = peak_ang_vel_rad_s.max(step_ang_vel);
            assert!(
                step_ang_vel <= max_w + 1e-2,
                "frame {frame}: angular velocity {step_ang_vel:.3} rad/s ({:.1} deg/s) exceeded cap {max_w} rad/s",
                step_ang_vel.to_degrees()
            );
            let err_rad = quat_to_scaled_axis(cur_rot * target_rot.inverse()).length();
            assert!(
                err_rad <= prev_err_rad + 1e-4,
                "frame {frame}: 165 deg transition flipped/oscillated: prev_err={prev_err_rad:.5}, err={err_rad:.5}"
            );
            prev_out_rot = cur_rot;
            prev_err_rad = err_rad;
        }

        assert!(
            peak_ang_vel_rad_s.to_degrees() < 600.0,
            "peak angular velocity {:.1} deg/s must stay strictly < 600 deg/s",
            peak_ang_vel_rad_s.to_degrees()
        );
        assert!(
            prev_err_rad.to_degrees() < 0.25,
            "165 deg transition must converge cleanly to target, remaining error = {:.3} deg",
            prev_err_rad.to_degrees()
        );
        assert!(!init.is_active(), "inertializer must deactivate once converged");

        // 2. Sudden 165 deg loop-seam discontinuity during `apply_and_advance` without calling
        //    `capture_transition`: runtime guard must catch it and converge within cap!
        let mut seam_init = ActorInertializer::default();
        seam_init.apply_and_advance(&prev_pose, dt);
        assert!(!seam_init.is_active());

        let mut seam_prev_rot = start_rot;
        let mut seam_peak_vel = 0.0_f32;
        for frame in 0..180 {
            let out = seam_init.apply_and_advance(&target_pose, dt);
            let cur_rot = Quat::from_array(out[0].local_rotation.unwrap()).normalize();
            let ang_vel = seam_prev_rot.angle_between(cur_rot) / dt;
            seam_peak_vel = seam_peak_vel.max(ang_vel);
            assert!(
                ang_vel <= max_w + 1e-2,
                "loop-seam frame {frame}: velocity {ang_vel:.3} rad/s exceeded cap {max_w} rad/s"
            );
            seam_prev_rot = cur_rot;
        }
        assert!(seam_prev_rot.angle_between(target_rot).to_degrees() < 0.25);
        assert!(seam_peak_vel <= max_w + 1e-2);
        assert!(!seam_init.is_active());
    }

    #[test]
    fn dropped_bone_holds_last_rotation_and_decays_weight_to_zero() {
        let mut init = ActorInertializer::with_config(InertializeConfig {
            half_life_sec: 0.06,
            max_angular_vel_rad_per_sec: DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC,
        });
        let q90 = Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let q_target = Quat::from_rotation_z(80.0_f32.to_radians());
        let prev_pose = vec![make_override(SKEL_HEAD, None, q90)];
        let target_pose = vec![make_override(SKEL_HEAD, None, q_target)];
        init.capture_transition(&prev_pose, &target_pose, 0.06);

        let dt = 1.0 / 60.0;
        init.apply_and_advance(&target_pose, dt);
        assert!(init.is_active());

        let mut weights = Vec::new();
        for frame in 0..45 {
            // Drop SKEL_HEAD completely from the incoming target pose (partial clip handback).
            let out = init.apply_and_advance(&[], dt);
            if let Some(ov) = out.iter().find(|o| o.bone_id == SKEL_HEAD) {
                let r = Quat::from_array(ov.local_rotation.unwrap()).normalize();
                let drift_from_q90_deg = r.angle_between(q90).to_degrees();
                assert!(
                    drift_from_q90_deg < 12.0,
                    "frame {frame}: dropped bone must hold last pose instead of snapping to identity (drift={drift_from_q90_deg:.2} deg)"
                );
                weights.push(ov.weight);
            }
        }
        assert!(weights.len() >= 5, "dropped bone should fade out smoothly over several ticks");
        assert!(
            weights.windows(2).all(|w| w[1] < w[0]),
            "dropped bone override weight must decay strictly monotonically: {weights:?}"
        );
        for _ in 0..60 {
            init.apply_and_advance(&[], dt);
        }
        assert!(!init.is_active(), "inertializer must deactivate once dropped weight decays below eps");
    }

    #[test]
    fn mid_transition_second_jump_stays_under_cap_and_syncs_translation_half_life() {
        let dt = 1.0 / 60.0;
        let max_w = DEFAULT_MAX_ANGULAR_VEL_RAD_PER_SEC;
        let mut init = ActorInertializer::with_config(InertializeConfig {
            half_life_sec: 0.05,
            max_angular_vel_rad_per_sec: max_w,
        });

        let q0 = Quat::IDENTITY;
        let q1 = Quat::from_rotation_z(165.0_f32.to_radians());
        let q2 = Quat::IDENTITY;
        let p0 = [0.0_f32, 0.0, 0.0];
        let p1 = [0.50_f32, 0.0, 0.0];

        // 1) Start an active transition with both translation & 165 deg rotation discontinuity.
        let pose0 = [make_override(SKEL_PELVIS, Some(p0), q0)];
        let pose1 = [make_override(SKEL_PELVIS, Some(p1), q1)];
        init.apply_and_advance(&pose0, dt);
        init.capture_transition(&pose0, &pose1, 0.05);
        assert!(init.is_active());

        // Compare how fast pos_offset decays vs fast base half-life (0.05s):
        // dead-blend stretched half-life (~0.30s) must keep > 80% of initial pos_offset after 1 tick.
        let out1 = init.apply_and_advance(&pose1, dt);
        let cur_p1 = Vec3::from_array(out1[0].local_translation.unwrap());
        let err_p1 = (Vec3::from_array(p1) - cur_p1).length();
        let mut pure_fast_pos = Vec3::new(-0.50, 0.0, 0.0);
        let mut pure_fast_vel = Vec3::ZERO;
        (pure_fast_pos, pure_fast_vel) = damper_exact_vec3(pure_fast_pos, pure_fast_vel, 0.05, dt);
        let _ = pure_fast_vel;
        assert!(
            err_p1 > pure_fast_pos.length() + 1e-3,
            "translation must decay at synchronized slower dead-blend half-life ({err_p1:.4} vs fast {:.4})",
            pure_fast_pos.length()
        );

        let mut prev_rot = Quat::from_array(out1[0].local_rotation.unwrap()).normalize();
        for _ in 0..8 {
            let out = init.apply_and_advance(&pose1, dt);
            prev_rot = Quat::from_array(out[0].local_rotation.unwrap()).normalize();
        }
        assert!(init.is_active(), "inertializer must still be active mid-transition");

        // 2) Inject a SECOND 165 deg target jump while `init.is_active() == true`!
        let pose2 = [make_override(SKEL_PELVIS, Some(p1), q2)];
        let mut peak_vel = 0.0_f32;
        for frame in 0..180 {
            let out = init.apply_and_advance(&pose2, dt);
            let cur_rot = Quat::from_array(out[0].local_rotation.unwrap()).normalize();
            let ang_vel = prev_rot.angle_between(cur_rot) / dt;
            peak_vel = peak_vel.max(ang_vel);
            assert!(
                ang_vel <= max_w + 1e-2,
                "mid-transition frame {frame}: velocity {ang_vel:.3} rad/s exceeded cap {max_w} rad/s"
            );
            prev_rot = cur_rot;
        }
        assert!(peak_vel.to_degrees() < 600.0);
        assert!(prev_rot.angle_between(q2).to_degrees() < 0.25);
    }
}
