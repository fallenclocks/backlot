//! Framerate-independent second-order spring bone dynamics and procedural breathing.
//!
//! Uses `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left, `-X` right).

use std::collections::{BTreeMap, BTreeSet};
use std::f32::consts::PI;

use backlot_bridge::bones::{is_canonical_biped_bone, resolve_bone_id, SKEL_SPINE2, SKEL_SPINE3};
use backlot_bridge::types::{ActorStateFlags, BonePoseOverride, EntityHandle, TransformPod, WorldSnapshot};
use backlot_bridge::{hash_canonical_str, SceneCommand};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

const fn default_freq_hz() -> f32 {
    4.0
}

const fn default_damping() -> f32 {
    0.55
}

const fn default_max_offset_mm() -> f32 {
    25.0
}

const fn default_max_rot_deg() -> f32 {
    18.0
}

const fn default_unit_gain() -> f32 {
    1.0
}

/// Execution scope controlling where a [`SpringBoneSpec`] is evaluated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpringScope {
    /// Evaluated only while the actor participates in an active Backlot scene (default).
    #[default]
    SceneOnly,
    /// Evaluated outside scenes by the opt-in LOD-gated [`AmbientSpringRunner`].
    Ambient,
    /// Evaluated both inside scenes and in ambient gameplay.
    Both,
}

/// Spherical collider attached to a reference bone for CBPC-style spring deflection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringColliderSpec {
    pub bone: String,
    #[serde(default)]
    pub offset_local: [f32; 3],
    pub radius_m: f32,
}

/// Authoring specification for a single secondary-motion spring bone channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringBoneSpec {
    pub id: String,
    pub bone: String,
    #[serde(default = "default_freq_hz")]
    pub freq_hz: f32,
    #[serde(default = "default_damping")]
    pub damping: f32,
    #[serde(default)]
    pub response: f32,
    #[serde(default = "default_max_offset_mm")]
    pub max_offset_mm: f32,
    #[serde(default = "default_max_rot_deg")]
    pub max_rot_deg: f32,
    #[serde(default)]
    pub gravity_bias: [f32; 3],
    #[serde(default)]
    pub scope: SpringScope,
    #[serde(default)]
    pub condition: Option<String>,
    #[serde(default = "default_unit_gain")]
    pub linear_gain: f32,
    #[serde(default = "default_unit_gain")]
    pub rot_gain: f32,
    #[serde(default)]
    pub colliders: Vec<SpringColliderSpec>,
}

impl Default for SpringBoneSpec {
    fn default() -> Self {
        Self {
            id: String::new(),
            bone: String::new(),
            freq_hz: default_freq_hz(),
            damping: default_damping(),
            response: 0.0,
            max_offset_mm: default_max_offset_mm(),
            max_rot_deg: default_max_rot_deg(),
            gravity_bias: [0.0; 3],
            scope: SpringScope::SceneOnly,
            condition: None,
            linear_gain: default_unit_gain(),
            rot_gain: default_unit_gain(),
            colliders: Vec::new(),
        }
    }
}

/// Per-bone dynamic state for second-order spring simulation.
#[derive(Debug, Clone, Default)]
pub struct SpringBoneChannelState {
    /// Displacement in meters.
    pub y: Vec3,
    /// Velocity in m/s.
    pub yd: Vec3,
    /// Previous target/parent world position in meters.
    pub prev_x: Option<Vec3>,
}

/// Per-actor runtime evaluating second-order spring bones into `BonePoseOverride`s.
#[derive(Debug, Clone)]
pub struct ActorSpringBoneRuntime {
    states: BTreeMap<u16, SpringBoneChannelState>,
    pub scale: f32,
}

impl Default for ActorSpringBoneRuntime {
    fn default() -> Self {
        Self {
            states: BTreeMap::new(),
            scale: 1.0,
        }
    }
}

impl ActorSpringBoneRuntime {
    /// Create a new spring-bone runtime with `scale = 1.0`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear all accumulated per-bone spring states.
    pub fn reset(&mut self) {
        self.states.clear();
    }

    /// Inspect the current channel state for a given bone ID, if initialized.
    pub fn channel_state(&self, bone_id: u16) -> Option<&SpringBoneChannelState> {
        self.states.get(&bone_id)
    }

    /// Advance all configured spring bone channels by `dt` seconds and return
    /// clamped local `BonePoseOverride`s.
    pub fn step(
        &mut self,
        specs: &[SpringBoneSpec],
        parent_world_poses: &[(u16, TransformPod)],
        collision_impulses: &[(u16, Vec3)],
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        if !self.scale.is_finite() || self.scale <= 1e-4 {
            return Vec::new();
        }
        if !dt.is_finite() || dt <= 0.0 {
            return Vec::new();
        }

        let effective_scale = self.scale.max(0.0);

        let mut pose_map: BTreeMap<u16, TransformPod> = BTreeMap::new();
        for &(bone_id, pod) in parent_world_poses {
            pose_map.insert(bone_id, pod);
        }

        let mut impulse_map: BTreeMap<u16, Vec3> = BTreeMap::new();
        for &(bone_id, impulse) in collision_impulses {
            if impulse.is_finite() {
                *impulse_map.entry(bone_id).or_insert(Vec3::ZERO) += impulse;
            }
        }

        let mut overrides = Vec::with_capacity(specs.len());

        for spec in specs {
            let bone_id = resolve_bone_id(&spec.bone);
            let parent_pod = pose_map
                .get(&bone_id)
                .copied()
                .unwrap_or(TransformPod::IDENTITY);

            let raw_pos = parent_pod.position_vec3();
            let x_curr = if raw_pos.is_finite() {
                raw_pos
            } else {
                Vec3::ZERO
            };
            let q_world = parent_pod.rotation_quat();

            let f = sanitize_pos(spec.freq_hz, default_freq_hz()).max(0.1);
            let zeta = sanitize_pos(spec.damping, default_damping()).max(0.05);
            let r = if spec.response.is_finite() {
                spec.response
            } else {
                0.0
            };

            let two_pi_f = 2.0 * PI * f;
            let k1 = zeta / (PI * f);
            let k2 = 1.0 / (two_pi_f * two_pi_f);
            let k3 = r * zeta / two_pi_f;
            let k2_stable = k2
                .max(dt * dt * 0.5 + dt * k1 * 0.5)
                .max(dt * k1);

            let state = self.states.entry(bone_id).or_default();
            if !state.y.is_finite() {
                state.y = Vec3::ZERO;
            }
            if !state.yd.is_finite() {
                state.yd = Vec3::ZERO;
            }

            let (dx, parent_vel) = match state.prev_x {
                Some(prev) if prev.is_finite() => {
                    let delta = x_curr - prev;
                    (delta, delta / dt)
                }
                _ => (Vec3::ZERO, Vec3::ZERO),
            };
            state.prev_x = Some(x_curr);

            if let Some(&impulse) = impulse_map.get(&bone_id) {
                state.yd += impulse;
            }

            let gravity = Vec3::from_array(spec.gravity_bias);
            let gravity_acc = if gravity.is_finite() {
                gravity
            } else {
                Vec3::ZERO
            };

            // Semi-implicit Euler integration with unconditionally stable k2_stable.
            state.y = state.y + state.yd * dt - dx;
            let target = k2 * gravity_acc + k3 * parent_vel;
            let accel = (target - state.y - k1 * (state.yd - parent_vel)) / k2_stable;
            state.yd += accel * dt;

            if !state.y.is_finite() {
                state.y = Vec3::ZERO;
            }
            if !state.yd.is_finite() {
                state.yd = Vec3::ZERO;
            }

            // Apply CBPC-style spherical collider deflection if any configured collider overlaps.
            for col in &spec.colliders {
                if !col.radius_m.is_finite() || col.radius_m <= 0.0 {
                    continue;
                }
                let col_bone = resolve_bone_id(&col.bone);
                if let Some(col_pod) = pose_map.get(&col_bone) {
                    let col_center = col_pod.position_vec3()
                        + col_pod.rotation_quat() * Vec3::from_array(col.offset_local);
                    let bone_world = x_curr + state.y;
                    let diff = bone_world - col_center;
                    let dist = diff.length();
                    if dist.is_finite() && dist < col.radius_m {
                        let normal = if dist > 1e-5 {
                            diff / dist
                        } else {
                            Vec3::Y
                        };
                        let push = normal * (col.radius_m - dist);
                        state.y += push;
                        state.yd += push / dt.max(1e-3);
                    }
                }
            }

            let linear_gain = if spec.linear_gain.is_finite() {
                spec.linear_gain.clamp(0.0, 4.0)
            } else {
                1.0
            };
            let rot_gain = if spec.rot_gain.is_finite() {
                spec.rot_gain.clamp(0.0, 4.0)
            } else {
                1.0
            };

            let max_offset_m = sanitize_non_neg(spec.max_offset_mm, default_max_offset_mm())
                * 0.001
                * effective_scale
                * linear_gain;
            if max_offset_m <= 0.0 {
                state.y = Vec3::ZERO;
            } else {
                let len_sq = state.y.length_squared();
                if len_sq > max_offset_m * max_offset_m {
                    state.y *= max_offset_m / len_sq.sqrt();
                }
            }

            let local_offset = (q_world.inverse() * state.y) * linear_gain;
            let max_rot_rad = sanitize_non_neg(spec.max_rot_deg, default_max_rot_deg())
                .to_radians()
                * effective_scale
                * rot_gain;
            let local_rot = offset_to_clamped_rotation(local_offset, max_offset_m, max_rot_rad);

            overrides.push(BonePoseOverride {
                bone_id,
                local_translation: Some(local_offset.to_array()),
                local_rotation: Some(local_rot.to_array()),
                local_scale: None,
                weight: 1.0,
            });
        }

        overrides
    }
}

/// Opt-in LOD-gated ambient spring runner for custom/non-RAGE secondary-motion bones.
///
/// By default (`allow_canonical_bones = false`), skips all 22 canonical biped bones so RAGE's
/// native hair/cloth simulation is never fought, and automatically suspends/resets actors in
/// `DEAD`, `RAGDOLL`, or `CUTSCENE` states.
#[derive(Debug, Clone)]
pub struct AmbientSpringRunner {
    pub enabled: bool,
    pub lod_radius_m: f32,
    pub max_active_actors: usize,
    pub allow_canonical_bones: bool,
    runtimes: BTreeMap<EntityHandle, ActorSpringBoneRuntime>,
}

impl Default for AmbientSpringRunner {
    fn default() -> Self {
        Self {
            enabled: false,
            lod_radius_m: 15.0,
            max_active_actors: 16,
            allow_canonical_bones: false,
            runtimes: BTreeMap::new(),
        }
    }
}

impl AmbientSpringRunner {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            ..Default::default()
        }
    }

    pub fn active_actor_count(&self) -> usize {
        self.runtimes.len()
    }

    pub fn clear(&mut self) {
        self.runtimes.clear();
    }

    /// Evaluate ambient spring specs for eligible nearby actors and emit additive
    /// `SceneCommand::ApplyBonePoseOverrides` commands.
    pub fn tick(
        &mut self,
        world: &WorldSnapshot,
        specs: &[SpringBoneSpec],
        active_scene_actors: &[EntityHandle],
        out_cmds: &mut Vec<SceneCommand>,
    ) {
        if !self.enabled || specs.is_empty() {
            self.runtimes.clear();
            return;
        }
        let dt = world.delta_sec;
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let ambient_specs: Vec<SpringBoneSpec> = specs
            .iter()
            .filter(|s| matches!(s.scope, SpringScope::Ambient | SpringScope::Both))
            .filter(|s| self.allow_canonical_bones || !is_canonical_biped_bone(resolve_bone_id(&s.bone)))
            .cloned()
            .collect();
        if ambient_specs.is_empty() {
            self.runtimes.clear();
            return;
        }

        let focus_pos = world
            .actors
            .iter()
            .find(|a| a.handle == world.player_handle)
            .map(|a| a.root.position_vec3())
            .unwrap_or(Vec3::ZERO);
        let lod_r = if self.lod_radius_m.is_finite() && self.lod_radius_m > 0.0 {
            self.lod_radius_m
        } else {
            15.0
        };
        let blocked_flags =
            ActorStateFlags::DEAD | ActorStateFlags::RAGDOLL | ActorStateFlags::CUTSCENE;

        let mut candidates: Vec<(f32, usize)> = Vec::new();
        for (idx, actor) in world.actors.iter().enumerate() {
            if !actor.handle.is_valid()
                || actor.flags.intersects(blocked_flags)
                || active_scene_actors.contains(&actor.handle)
            {
                continue;
            }
            let dist = actor.root.position_vec3().distance(focus_pos);
            if dist.is_finite() && dist <= lod_r {
                candidates.push((dist, idx));
            }
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
        candidates.truncate(self.max_active_actors.max(1));

        let mut kept: BTreeSet<EntityHandle> = BTreeSet::new();
        let clip_hash = hash_canonical_str("backlot:ambient_springs");

        for (_, idx) in candidates {
            let actor = &world.actors[idx];
            kept.insert(actor.handle);
            let mut poses: Vec<(u16, TransformPod)> = Vec::new();
            let (start, len) = actor.bone_slice;
            let start_u = start as usize;
            let end_u = start_u.saturating_add(len as usize);
            if let Some(slice) = world.bones.get(start_u..end_u) {
                poses.extend_from_slice(slice);
            }
            if poses.is_empty() {
                for sp in &ambient_specs {
                    poses.push((resolve_bone_id(&sp.bone), actor.root));
                }
            }
            let rt = self.runtimes.entry(actor.handle).or_default();
            let overrides = rt.step(&ambient_specs, &poses, &[], dt);
            if !overrides.is_empty() {
                out_cmds.push(SceneCommand::ApplyBonePoseOverrides {
                    actor: actor.handle,
                    clip_hash,
                    bone_mask: u64::MAX,
                    additive: true,
                    weight: 1.0,
                    overrides,
                });
            }
        }

        self.runtimes.retain(|h, _| kept.contains(h));
    }
}

/// Compute auto-damped procedural chest expansion and micro-sway on `SKEL_Spine2`
/// and `SKEL_Spine3` scaled continuously by normalized `stamina`, `stress`, and `engagement`.
pub fn compute_procedural_breathing(
    time_sec: f32,
    stamina: f32,
    stress: f32,
    engagement: f32,
) -> Vec<BonePoseOverride> {
    let t = if time_sec.is_finite() { time_sec } else { 0.0 };
    let stamina_n = clamp_unit(stamina);
    let stress_n = clamp_unit(stress);
    let engagement_n = clamp_unit(engagement);

    let fatigue = 1.0 - stamina_n;
    let exertion = (0.55 * fatigue + 0.30 * stress_n + 0.15 * engagement_n).clamp(0.0, 1.0);

    // 0.25 Hz at calm rest up to 0.65 Hz under full exertion/stress.
    let freq_hz = 0.25 + 0.40 * exertion;
    let phase = 2.0 * PI * freq_hz * t;

    let amp_scale = 0.35 + 0.65 * exertion;
    let chest_cycle = 0.5 * (phase.sin() + 0.25 * (2.0 * phase).sin());

    // Engagement damps lateral micro-sway for steadier focus.
    let sway_damping = 1.0 - 0.35 * engagement_n;
    let sway = (0.5 * phase + 0.7).sin() * sway_damping;

    // z_up_rh: -Y is forward, +Z is up, +X is left.
    let spine2_trans = Vec3::new(
        0.0,
        -0.0025 * amp_scale * chest_cycle,
        0.0030 * amp_scale * chest_cycle,
    );
    let spine2_rot = Quat::from_euler(
        EulerRot::XYZ,
        0.018 * amp_scale * chest_cycle,
        0.006 * amp_scale * sway,
        0.008 * amp_scale * sway,
    )
    .normalize();

    let spine3_trans = Vec3::new(
        0.0,
        -0.0035 * amp_scale * chest_cycle,
        0.0040 * amp_scale * chest_cycle,
    );
    let spine3_rot = Quat::from_euler(
        EulerRot::XYZ,
        0.025 * amp_scale * chest_cycle,
        -0.005 * amp_scale * sway,
        0.010 * amp_scale * sway,
    )
    .normalize();

    vec![
        BonePoseOverride {
            bone_id: SKEL_SPINE2,
            local_translation: Some(spine2_trans.to_array()),
            local_rotation: Some(spine2_rot.to_array()),
            local_scale: None, weight: 1.0,
        },
        BonePoseOverride {
            bone_id: SKEL_SPINE3,
            local_translation: Some(spine3_trans.to_array()),
            local_rotation: Some(spine3_rot.to_array()),
            local_scale: None, weight: 1.0,
        },
    ]
}

fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_pos(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

fn sanitize_non_neg(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        fallback
    }
}

fn offset_to_clamped_rotation(local_offset: Vec3, max_offset_m: f32, max_rot_rad: f32) -> Quat {
    if max_rot_rad <= 1e-6 || max_offset_m <= 1e-6 || !local_offset.is_finite() {
        return Quat::IDENTITY;
    }
    let len_sq = local_offset.length_squared();
    if len_sq <= 1e-10 {
        return Quat::IDENTITY;
    }
    let len = len_sq.sqrt();
    let ratio = (len / max_offset_m).clamp(0.0, 1.0);
    let cross = Vec3::Z.cross(local_offset);
    if cross.length_squared() > 1e-10 {
        Quat::from_axis_angle(cross.normalize(), ratio * max_rot_rad).normalize()
    } else {
        let sign = if local_offset.z >= 0.0 { 1.0 } else { -1.0 };
        Quat::from_axis_angle(Vec3::X, sign * ratio * max_rot_rad * 0.5).normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_spec() -> SpringBoneSpec {
        SpringBoneSpec {
            id: "chest_jiggle".to_string(),
            bone: "SKEL_Spine3".to_string(),
            freq_hz: 4.0,
            damping: 0.55,
            response: 0.2,
            max_offset_mm: 25.0,
            max_rot_deg: 18.0,
            gravity_bias: [0.0, 0.0, -1.5],
            ..Default::default()
        }
    }

    #[test]
    fn unconditional_stability_across_framerates() {
        let spec = test_spec();
        let bone_id = resolve_bone_id(&spec.bone);

        for &hz in &[30.0_f32, 60.0, 120.0, 240.0] {
            let dt = 1.0 / hz;
            let mut runtime = ActorSpringBoneRuntime::default();
            let steps = (hz * 2.0) as usize;

            for i in 0..steps {
                let t = i as f32 * dt;
                let pos = [0.15 * (t * 8.0).sin(), -0.25 * t, 1.2 + 0.05 * (t * 12.0).cos()];
                let pose = TransformPod::from_glam(Vec3::from_array(pos), Quat::IDENTITY);
                let overrides = runtime.step(
                    std::slice::from_ref(&spec),
                    &[(bone_id, pose)],
                    &[],
                    dt,
                );

                assert_eq!(overrides.len(), 1, "expected 1 override at {hz} Hz");
                let ov = &overrides[0];
                assert_eq!(ov.bone_id, bone_id);
                assert!((ov.weight - 1.0).abs() < 1e-6);

                let trans = Vec3::from_array(ov.local_translation.unwrap());
                assert!(trans.is_finite(), "non-finite translation at {hz} Hz");
                assert!(
                    trans.length() <= 0.025 + 1e-4,
                    "translation exceeded clamp at {hz} Hz: {}",
                    trans.length()
                );

                let rot = Quat::from_array(ov.local_rotation.unwrap());
                assert!(rot.is_finite(), "non-finite rotation at {hz} Hz");
                assert!((rot.length() - 1.0).abs() < 1e-4);
            }

            let state = runtime.channel_state(bone_id).unwrap();
            assert!(state.y.is_finite());
            assert!(state.yd.is_finite());
        }
    }

    #[test]
    fn collision_impulse_recoils_and_settles_toward_rest() {
        let spec = SpringBoneSpec {
            id: "ponytail".to_string(),
            bone: "SKEL_Head".to_string(),
            freq_hz: 4.0,
            damping: 0.65,
            response: 0.0,
            max_offset_mm: 30.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, 0.0],
            ..Default::default()
        };
        let bone_id = resolve_bone_id(&spec.bone);
        let pose = TransformPod::IDENTITY;
        let mut runtime = ActorSpringBoneRuntime::default();
        let dt = 1.0 / 60.0;

        // Apply strong collision impulse on frame 0.
        let overrides_hit = runtime.step(
            std::slice::from_ref(&spec),
            &[(bone_id, pose)],
            &[(bone_id, Vec3::new(0.8, 0.0, 0.0))],
            dt,
        );
        let recoil_x = overrides_hit[0].local_translation.unwrap()[0];
        assert!(recoil_x > 0.005, "expected positive X recoil, got {recoil_x}");

        let mut peak = recoil_x;
        for _ in 0..10 {
            let ov = runtime.step(std::slice::from_ref(&spec), &[(bone_id, pose)], &[], dt);
            peak = peak.max(Vec3::from_array(ov[0].local_translation.unwrap()).length());
        }

        // Settle over 2 seconds with no further impulses.
        let mut final_len = peak;
        for _ in 0..120 {
            let ov = runtime.step(std::slice::from_ref(&spec), &[(bone_id, pose)], &[], dt);
            final_len = Vec3::from_array(ov[0].local_translation.unwrap()).length();
        }
        assert!(
            final_len < peak * 0.05 && final_len < 1e-3,
            "expected damped settle toward rest; peak={peak}, final={final_len}"
        );
    }

    #[test]
    fn zero_scale_produces_empty_overrides() {
        let spec = test_spec();
        let bone_id = resolve_bone_id(&spec.bone);
        let mut runtime = ActorSpringBoneRuntime {
            scale: 0.0,
            ..Default::default()
        };

        let overrides = runtime.step(
            &[spec],
            &[(bone_id, TransformPod::IDENTITY)],
            &[(bone_id, Vec3::new(1.0, 0.0, 0.0))],
            1.0 / 60.0,
        );
        assert!(overrides.is_empty());
    }

    #[test]
    fn procedural_breathing_is_bounded_and_smooth() {
        let meters = [
            (1.0_f32, 0.0_f32, 0.0_f32),
            (0.5, 0.5, 0.5),
            (0.0, 1.0, 1.0),
            (f32::NAN, -2.0, 5.0),
        ];

        for &(stamina, stress, engagement) in &meters {
            let mut prev_s2: Option<Vec3> = None;
            for step in 0..240 {
                let t = step as f32 / 60.0;
                let overrides = compute_procedural_breathing(t, stamina, stress, engagement);
                assert_eq!(overrides.len(), 2);
                assert_eq!(overrides[0].bone_id, SKEL_SPINE2);
                assert_eq!(overrides[1].bone_id, SKEL_SPINE3);

                for ov in &overrides {
                    let tr = Vec3::from_array(ov.local_translation.unwrap());
                    let rot = Quat::from_array(ov.local_rotation.unwrap());
                    assert!(tr.is_finite());
                    assert!(rot.is_finite());
                    assert!(tr.length() <= 0.01, "breathing translation too large: {tr:?}");
                    assert!((rot.length() - 1.0).abs() < 1e-4);
                }

                let cur_s2 = Vec3::from_array(overrides[0].local_translation.unwrap());
                if let Some(prev) = prev_s2 {
                    let delta = (cur_s2 - prev).length();
                    assert!(delta < 0.002, "breathing step discontinuity: {delta}");
                }
                prev_s2 = Some(cur_s2);
            }
        }
    }

    #[test]
    fn spec_serde_defaults_and_deny_unknown_fields() {
        let json = r#"{"id":"cape","bone":"SKEL_Spine2"}"#;
        let spec: SpringBoneSpec = serde_json::from_str(json).expect("valid minimal spec");
        assert!((spec.freq_hz - 4.0).abs() < 1e-6);
        assert!((spec.damping - 0.55).abs() < 1e-6);
        assert!((spec.response - 0.0).abs() < 1e-6);
        assert!((spec.max_offset_mm - 25.0).abs() < 1e-6);
        assert!((spec.max_rot_deg - 18.0).abs() < 1e-6);
        assert_eq!(spec.gravity_bias, [0.0, 0.0, 0.0]);

        let bad_json = r#"{"id":"cape","bone":"SKEL_Spine2","extra":1}"#;
        assert!(serde_json::from_str::<SpringBoneSpec>(bad_json).is_err());
    }

    #[test]
    fn variable_hitching_dt_and_nan_inf_are_stable() {
        let mut rt = ActorSpringBoneRuntime::new();
        let specs = [SpringBoneSpec {
            id: "antenna".to_string(),
            bone: "800".to_string(),
            freq_hz: 5.0,
            damping: 0.5,
            response: 0.4,
            max_offset_mm: 40.0,
            max_rot_deg: 20.0,
            gravity_bias: [0.0, 0.0, -1.0],
            ..Default::default()
        }];
        let bone_id = resolve_bone_id("800");
        let poses = [(
            bone_id,
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.0), Quat::IDENTITY),
        )];
        let dts = [0.001, 0.25, 0.008, 0.12, 0.016, 0.30, 0.004];
        for (i, &dt) in dts.iter().enumerate() {
            let impulses = if i == 1 {
                vec![(bone_id, Vec3::new(1.5, -0.5, 0.2))]
            } else {
                Vec::new()
            };
            let out = rt.step(&specs, &poses, &impulses, dt);
            assert_eq!(out.len(), 1);
            let tr = Vec3::from_array(out[0].local_translation.unwrap());
            let rot = Quat::from_array(out[0].local_rotation.unwrap());
            assert!(tr.is_finite());
            assert!(rot.is_finite());
            assert!(tr.length() <= 0.04 + 1e-5);
        }

        // NaN/Inf inputs must return empty or finite outputs without poisoning state.
        assert!(rt.step(&specs, &poses, &[], f32::NAN).is_empty());
        assert!(rt.step(&specs, &poses, &[], f32::INFINITY).is_empty());
        assert!(rt.step(&specs, &poses, &[], 0.0).is_empty());

        let nan_poses = [(
            bone_id,
            TransformPod {
                position: [f32::NAN, f32::INFINITY, 0.0],
                rotation: [f32::NAN, 0.0, 0.0, 1.0],
            },
        )];
        let nan_impulses = [(bone_id, Vec3::splat(f32::NAN))];
        let safe = rt.step(&specs, &nan_poses, &nan_impulses, 0.016);
        assert_eq!(safe.len(), 1);
        assert!(Vec3::from_array(safe[0].local_translation.unwrap()).is_finite());
        assert!(Quat::from_array(safe[0].local_rotation.unwrap()).is_finite());
    }

    #[test]
    fn three_bone_articulated_prop_spring_chain() {
        let mut rt = ActorSpringBoneRuntime::new();
        let specs = [
            SpringBoneSpec {
                id: "prop_seg_0".to_string(),
                bone: "900".to_string(),
                freq_hz: 4.5,
                damping: 0.6,
                max_offset_mm: 30.0,
                max_rot_deg: 15.0,
                ..Default::default()
            },
            SpringBoneSpec {
                id: "prop_seg_1".to_string(),
                bone: "901".to_string(),
                freq_hz: 3.5,
                damping: 0.55,
                max_offset_mm: 35.0,
                max_rot_deg: 18.0,
                ..Default::default()
            },
            SpringBoneSpec {
                id: "prop_seg_2".to_string(),
                bone: "902".to_string(),
                freq_hz: 2.8,
                damping: 0.5,
                max_offset_mm: 40.0,
                max_rot_deg: 22.0,
                ..Default::default()
            },
        ];

        let b0 = resolve_bone_id("900");
        let b1 = resolve_bone_id("901");
        let b2 = resolve_bone_id("902");
        let poses = [
            (b0, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.5), Quat::IDENTITY)),
            (b1, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.8), Quat::IDENTITY)),
            (b2, TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.1), Quat::IDENTITY)),
        ];

        let out_hit = rt.step(
            &specs,
            &poses,
            &[(b1, Vec3::new(0.4, 0.0, 0.0)), (b2, Vec3::new(0.8, 0.0, 0.0))],
            1.0 / 60.0,
        );
        assert_eq!(out_hit.len(), 3);
        let disp_b2 = Vec3::from_array(out_hit[2].local_translation.unwrap()).length();
        assert!(disp_b2 > 1e-4, "expected tip displacement from impulse");

        for _ in 0..180 {
            rt.step(&specs, &poses, &[], 1.0 / 60.0);
        }
        let settled_b2 = rt.channel_state(b2).unwrap().y.length();
        assert!(settled_b2 < 1e-3, "expected 3-bone prop to settle, got {settled_b2}");
    }

    #[test]
    fn ambient_spring_runner_lod_gates_skips_dead_and_protects_canonical_bones() {
        let mut runner = AmbientSpringRunner::new(true);
        runner.lod_radius_m = 10.0;

        let specs = vec![
            SpringBoneSpec {
                id: "custom_pendant".to_string(),
                bone: "PROP_Pendant_01".to_string(),
                scope: SpringScope::Ambient,
                gravity_bias: [0.0, 0.0, -9.81],
                ..Default::default()
            },
            SpringBoneSpec {
                id: "canonical_blocked".to_string(),
                bone: "SKEL_Head".to_string(),
                scope: SpringScope::Ambient,
                ..Default::default()
            },
        ];

        let mut world = WorldSnapshot::with_capacity(8, 64, 4, 4);
        world.delta_sec = 1.0 / 60.0;
        let player = EntityHandle::new(1, 1);
        let dead_npc = EntityHandle::new(2, 1);
        let far_npc = EntityHandle::new(3, 1);
        world.player_handle = player;

        let make_actor = |handle, pos, flags| backlot_bridge::ActorSnapshot {
            handle,
            actor_seed: u64::from(handle.raw),
            archetype_hash: 1,
            root: TransformPod {
                position: pos,
                rotation: [0.0, 0.0, 0.0, 1.0],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: backlot_bridge::SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            flags,
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
        };

        world.actors.push(make_actor(player, [0.0, 0.0, 0.0], ActorStateFlags::IS_PLAYER));
        world.actors.push(make_actor(dead_npc, [2.0, 0.0, 0.0], ActorStateFlags::DEAD));
        world.actors.push(make_actor(far_npc, [25.0, 0.0, 0.0], ActorStateFlags::empty()));

        let mut cmds = Vec::new();
        runner.tick(&world, &specs, &[], &mut cmds);
        assert_eq!(runner.active_actor_count(), 1);
        assert_eq!(cmds.len(), 1);
        if let SceneCommand::ApplyBonePoseOverrides { actor, overrides, .. } = &cmds[0] {
            assert_eq!(*actor, player);
            // Canonical bone `SKEL_Head` was skipped because `allow_canonical_bones == false`.
            assert_eq!(overrides.len(), 1);
            assert_eq!(overrides[0].bone_id, resolve_bone_id("PROP_Pendant_01"));
        } else {
            panic!("expected ApplyBonePoseOverrides");
        }
    }
}
