//! Critically damped spring inertialization for smooth pose transitions.
//!
//! Operates in canonical `z_up_rh` (`-Y` forward, `+Z` up, `+X` left, `-X` right)
//! using parent-local `BonePoseOverride` transforms and deterministic `BTreeMap` state.

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::types::{BonePoseOverride, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};

use crate::rig_profile::RigProfile;

const DEFAULT_HALF_LIFE_SEC: f32 = 0.15;
const MIN_HALF_LIFE_SEC: f32 = 1e-6;
const CONVERGENCE_EPS: f32 = 1e-4;

/// Configuration for spring-based pose inertialization.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InertializeConfig {
    /// Time in seconds for the critically damped spring offset to decay by half.
    pub half_life_sec: f32,
}

impl Default for InertializeConfig {
    fn default() -> Self {
        Self {
            half_life_sec: DEFAULT_HALF_LIFE_SEC,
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

/// Stateful per-actor critically damped spring inertializer.
#[derive(Debug, Clone)]
pub struct ActorInertializer {
    states: BTreeMap<u16, InertializeBoneState>,
    half_life_sec: f32,
    active: bool,
}

impl Default for ActorInertializer {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            half_life_sec: DEFAULT_HALF_LIFE_SEC,
            active: false,
        }
    }
}

impl ActorInertializer {
    /// Returns `true` while any bone offset or velocity remains above convergence threshold.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Configured spring half-life in seconds.
    pub fn half_life_sec(&self) -> f32 {
        self.half_life_sec
    }

    /// Capture the pose and velocity discontinuity between `prev_pose` and `new_pose`.
    pub fn capture_transition(
        &mut self,
        prev_pose: &[BonePoseOverride],
        new_pose: &[BonePoseOverride],
        half_life_sec: f32,
    ) {
        self.half_life_sec = sanitize_half_life(half_life_sec);

        let mut prev_map = BTreeMap::new();
        for ov in prev_pose {
            prev_map.insert(ov.bone_id, extract_override_local(ov));
        }

        let mut new_map = BTreeMap::new();
        for ov in new_pose {
            new_map.insert(ov.bone_id, extract_override_local(ov));
        }

        let mut all_bones = BTreeSet::new();
        all_bones.extend(prev_map.keys().copied());
        all_bones.extend(new_map.keys().copied());

        for bone_id in all_bones {
            let (prev_pos, prev_rot) = prev_map
                .get(&bone_id)
                .copied()
                .unwrap_or((Vec3::ZERO, Quat::IDENTITY));
            let (new_pos, new_rot) = new_map
                .get(&bone_id)
                .copied()
                .unwrap_or((Vec3::ZERO, Quat::IDENTITY));

            let (prev_pos_vel, prev_ang_vel) = self
                .states
                .get(&bone_id)
                .map(|s| (s.last_pos_vel, s.last_ang_vel))
                .unwrap_or((Vec3::ZERO, Vec3::ZERO));

            let pos_offset = prev_pos - new_pos;
            let pos_vel = prev_pos_vel;
            let rot_offset = quat_to_scaled_axis(prev_rot * new_rot.inverse());
            let rot_vel = prev_ang_vel;

            self.states.insert(
                bone_id,
                InertializeBoneState {
                    pos_offset: sanitize_vec3(pos_offset),
                    pos_vel: sanitize_vec3(pos_vel),
                    rot_offset: sanitize_vec3(rot_offset),
                    rot_vel: sanitize_vec3(rot_vel),
                    last_pos: prev_pos,
                    last_rot: prev_rot,
                    last_pos_vel: sanitize_vec3(prev_pos_vel),
                    last_ang_vel: sanitize_vec3(prev_ang_vel),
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
        for ov in new_pose {
            new_has_translation.insert(ov.bone_id, ov.local_translation.is_some());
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
                Some(local_pos.to_array())
            } else if (local_pos - default_local_pos).length() > CONVERGENCE_EPS {
                // Only preserve translation override if the live bone visibly deviated from rest.
                Some((local_pos - default_local_pos).to_array())
            } else {
                None
            };

            prev_overrides.push(BonePoseOverride {
                bone_id,
                local_translation,
                local_rotation: Some(local_rot.to_array()),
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
                local_translation: if target_uses_translation || local_pos.length() > CONVERGENCE_EPS {
                    Some(local_pos.to_array())
                } else {
                    None
                },
                local_rotation: Some(local_rot.to_array()),
                weight: 1.0,
            });
        }

        self.capture_transition(&prev_overrides, new_pose, half_life_sec);
    }

    /// Advance spring decay by `dt` seconds and apply residual offsets onto `target_pose`.
    pub fn apply_and_advance(
        &mut self,
        target_pose: &[BonePoseOverride],
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let mut seen_bones = BTreeSet::new();
        let mut out = Vec::with_capacity(target_pose.len());

        for ov in target_pose {
            seen_bones.insert(ov.bone_id);
            let (target_pos, target_rot) = extract_override_local(ov);
            let existed = self.states.contains_key(&ov.bone_id);
            let state = self.states.entry(ov.bone_id).or_default();

            let (out_pos, out_rot) = if self.active {
                let (new_pos_off, new_pos_vel) = damper_exact_vec3(
                    state.pos_offset,
                    state.pos_vel,
                    self.half_life_sec,
                    safe_dt,
                );
                let (new_rot_off, new_rot_vel) = damper_exact_vec3(
                    state.rot_offset,
                    state.rot_vel,
                    self.half_life_sec,
                    safe_dt,
                );
                state.pos_offset = new_pos_off;
                state.pos_vel = new_pos_vel;
                state.rot_offset = new_rot_off;
                state.rot_vel = new_rot_vel;

                let blended_pos = sanitize_vec3(target_pos + new_pos_off);
                let blended_rot = sanitize_quat(scaled_axis_to_quat(new_rot_off) * target_rot);

                let local_translation =
                    if ov.local_translation.is_some() || new_pos_off.length_squared() > 1e-12 {
                        Some(blended_pos.to_array())
                    } else {
                        None
                    };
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
                    weight: ov.weight,
                });

                (blended_pos, blended_rot)
            } else {
                out.push(*ov);
                (target_pos, target_rot)
            };

            update_bone_velocity(state, out_pos, out_rot, safe_dt, existed);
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
                    let (new_pos_off, new_pos_vel) = damper_exact_vec3(
                        state.pos_offset,
                        state.pos_vel,
                        self.half_life_sec,
                        safe_dt,
                    );
                    let (new_rot_off, new_rot_vel) = damper_exact_vec3(
                        state.rot_offset,
                        state.rot_vel,
                        self.half_life_sec,
                        safe_dt,
                    );
                    state.pos_offset = new_pos_off;
                    state.pos_vel = new_pos_vel;
                    state.rot_offset = new_rot_off;
                    state.rot_vel = new_rot_vel;

                    let out_pos = sanitize_vec3(new_pos_off);
                    let out_rot = scaled_axis_to_quat(new_rot_off);
                    update_bone_velocity(state, out_pos, out_rot, safe_dt, true);

                    if !is_state_converged(state) {
                        out.push(BonePoseOverride {
                            bone_id,
                            local_translation: if out_pos.length_squared() > 1e-12 {
                                Some(out_pos.to_array())
                            } else {
                                None
                            },
                            local_rotation: Some(out_rot.to_array()),
                            weight: 1.0,
                        });
                    }
                }
            }

            let any_active = self.states.values().any(|s| !is_state_converged(s));
            if !any_active {
                self.active = false;
                for state in self.states.values_mut() {
                    state.pos_offset = Vec3::ZERO;
                    state.pos_vel = Vec3::ZERO;
                    state.rot_offset = Vec3::ZERO;
                    state.rot_vel = Vec3::ZERO;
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

fn extract_override_local(ov: &BonePoseOverride) -> (Vec3, Quat) {
    let pos = ov
        .local_translation
        .map(Vec3::from_array)
        .map(sanitize_vec3)
        .unwrap_or(Vec3::ZERO);
    let rot = ov
        .local_rotation
        .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]))
        .map(sanitize_quat)
        .unwrap_or(Quat::IDENTITY);
    (pos, rot)
}

fn update_bone_velocity(
    state: &mut InertializeBoneState,
    out_pos: Vec3,
    out_rot: Quat,
    dt: f32,
    had_prior_sample: bool,
) {
    if had_prior_sample && dt > 1e-6 {
        let lin_vel = (out_pos - state.last_pos) / dt;
        let delta_rot = sanitize_quat(out_rot * state.last_rot.inverse());
        let ang_vel = quat_to_scaled_axis(delta_rot) / dt;
        state.last_pos_vel = sanitize_vec3(lin_vel);
        state.last_ang_vel = sanitize_vec3(ang_vel);
    } else if !had_prior_sample {
        state.last_pos_vel = Vec3::ZERO;
        state.last_ang_vel = Vec3::ZERO;
    }
    state.last_pos = out_pos;
    state.last_rot = out_rot;
}

fn is_state_converged(state: &InertializeBoneState) -> bool {
    state.pos_offset.length() < CONVERGENCE_EPS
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
}
