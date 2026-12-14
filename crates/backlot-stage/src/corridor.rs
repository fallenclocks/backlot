//! Corridor contact solver: 5-DoF constrained sliding (2-DoF lateral centering,
//! 2-DoF angular cone alignment with hysteresis locking, 1-DoF bounded axial slide),
//! bone-anchored multi-waypoint Cubic Hermite spline chain conformance, hand-grip
//! drag/follow-through conforming, and 3-knob high-level biomechanical defaults.

use backlot_bridge::{
    bones::{
        PH_L_HAND, PH_R_HAND, SKEL_HEAD, SKEL_L_HAND, SKEL_L_THIGH, SKEL_PELVIS, SKEL_R_HAND,
        SKEL_R_THIGH,
    },
    resolve_bone_id, ActorSnapshot, BonePoseOverride, TransformPod, WorldSnapshot,
};
use glam::{Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    body_profile::ResolvedBodyProfile,
    ik::split_delta_by_yield,
    manifest::SocketSpec,
};

/// Pre-entry quadratic capture funnel depth (meters at `scale = 1.0`) guiding incoming probes
/// smoothly into the corridor centerline over `d in [-0.08 m, 0.0 m]` without nose/lip grazing.
pub const PRE_ENTRY_FUNNEL_DEPTH_M: f32 = 0.08;

/// World-space anatomical landmark frame resolved from live skeleton bones (`@role:face.*`,
/// `PH_{R,L}_Hand`, `SKEL_Pelvis`, `SKEL_Head`) with clean fallback when live facial bones are absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedLandmarkFrame {
    pub position_world: Vec3,
    pub rotation_world: Quat,
    pub outward_normal_world: Vec3,
    pub inward_axis_world: Vec3,
    pub used_live_facial_bones: bool,
}

fn find_live_bone(bones: &[(u16, TransformPod)], bone_id: u16) -> Option<TransformPod> {
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
}

fn build_corridor_basis_from_left_and_inward(left_raw: Vec3, inward_raw: Vec3) -> (Quat, Vec3, Vec3) {
    let inward = inward_raw.try_normalize().unwrap_or(Vec3::Y);
    let mut left = left_raw - inward * left_raw.dot(inward);
    if !left.is_finite() || left.length_squared() <= 1e-6 {
        let fallback = if inward.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
        left = fallback - inward * fallback.dot(inward);
    }
    let left = left.normalize_or(Vec3::X);
    let up = left.cross(inward).normalize_or(Vec3::Z);
    let left_ortho = inward.cross(up).normalize_or(left);
    let rot = Quat::from_mat3(&Mat3::from_cols(left_ortho, inward, up)).normalize();
    let outward = -inward;
    (rot, outward, inward)
}

/// Resolve an engine-agnostic semantic landmark (`"face.mouth_center"`, `"face.nose_tip"`,
/// `"face.jaw_hinge"`, `"pelvis.corridor_entry"`, `"hand.prop_socket_r"`, `"hand.prop_socket_l"`)
/// into a world-space corridor frame from live skeleton bones in `world.bones_for(actor)`.
///
/// Falls back cleanly to `(fallback_pos, fallback_rot)` whenever required live bones are absent.
pub fn resolve_semantic_landmark_world(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    landmark: &str,
    fallback_pos: Vec3,
    fallback_rot: Quat,
) -> ResolvedLandmarkFrame {
    resolve_semantic_landmark_from_bones(
        world.bones_for(actor),
        actor,
        landmark,
        fallback_pos,
        fallback_rot,
    )
}

fn resolve_semantic_landmark_from_bones(
    bones: &[(u16, TransformPod)],
    actor: &ActorSnapshot,
    landmark: &str,
    fallback_pos: Vec3,
    fallback_rot: Quat,
) -> ResolvedLandmarkFrame {
    let fb_pos = sanitize_vec3(fallback_pos, actor.root.position_vec3());
    let fb_rot = if fallback_rot.is_finite() && fallback_rot.length_squared() > 1e-8 {
        fallback_rot.normalize()
    } else {
        actor.root.rotation_quat()
    };
    let fb_inward = (fb_rot * Vec3::Y).normalize_or(Vec3::Y);
    let fb_outward = -fb_inward;
    let fallback_frame = ResolvedLandmarkFrame {
        position_world: fb_pos,
        rotation_world: fb_rot,
        outward_normal_world: fb_outward,
        inward_axis_world: fb_inward,
        used_live_facial_bones: false,
    };

    let head_tf = find_live_bone(bones, SKEL_HEAD);
    let head_rot = head_tf.map_or(fb_rot, |tf| tf.rotation_quat());

    match landmark.trim() {
        "face.mouth_center" => {
            let lip_upper_pos = find_live_bone(bones, resolve_bone_id("@role:face.lip_upper"))
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite());
            let lip_lower_pos = find_live_bone(bones, resolve_bone_id("@role:face.lip_lower"))
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite());
            let corner_l_pos = find_live_bone(bones, resolve_bone_id("@role:face.lip_corner_l"))
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite());
            let corner_r_pos = find_live_bone(bones, resolve_bone_id("@role:face.lip_corner_r"))
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite());
            let nose_tip_pos = find_live_bone(bones, resolve_bone_id("@role:face.nose_tip"))
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite());

            let mouth_pos = match (lip_upper_pos, lip_lower_pos) {
                (Some(u), Some(l)) => 0.5 * (u + l),
                (Some(u), None) => u,
                (None, Some(l)) => l,
                (None, None) => match (corner_l_pos, corner_r_pos) {
                    (Some(cl), Some(cr)) => 0.5 * (cl + cr),
                    _ => return fallback_frame,
                },
            };

            // Derive lateral axis from `(@role:face.lip_corner_r - @role:face.lip_corner_l)`.
            // In canonical `z_up_rh`, `Right = -X` and `Left = +X`, so `left_axis = -right_axis`.
            let left_axis = match (corner_l_pos, corner_r_pos) {
                (Some(cl), Some(cr)) => {
                    let right_vec = cr - cl;
                    if right_vec.length_squared() > 1e-6 {
                        (-right_vec).normalize()
                    } else {
                        (head_rot * Vec3::X).normalize_or(Vec3::X)
                    }
                }
                _ => (head_rot * Vec3::X).normalize_or(Vec3::X),
            };

            // Orthogonalize inward axis against `SKEL_Head` and `left_axis`.
            let head_inward = (head_rot * Vec3::Y).normalize_or(fb_inward);
            let mut inward_axis = (head_inward - left_axis * head_inward.dot(left_axis))
                .try_normalize()
                .unwrap_or(head_inward);

            // Nose-clearance guard: if live `@role:face.nose_tip` overhangs in front of the mouth
            // along the approach ray (`outward = -inward`), smoothly pitch `outward` slightly
            // downward away from the nose (and `inward` gently upward into the oral cavity,
            // clamped to `<= 18 deg`) so approaching probes never graze the nose tip.
            if let Some(nose_pos) = nose_tip_pos {
                let to_nose = nose_pos - mouth_pos;
                let up_axis = left_axis.cross(inward_axis).normalize_or(Vec3::Z);
                let outward_dir = -inward_axis;
                let nose_fwd = to_nose.dot(outward_dir);
                let nose_up = to_nose.dot(up_axis);
                if nose_fwd > 0.002 && nose_up > 0.0 {
                    // Desired minimum perpendicular clearance from approach ray to nose tip (`>= 28 mm`).
                    let min_clearance_m = 0.028_f32;
                    let current_clearance = nose_up;
                    if current_clearance < min_clearance_m {
                        let deficit = min_clearance_m - current_clearance;
                        let pitch_rad = (deficit / nose_fwd.max(0.015))
                            .atan()
                            .clamp(0.0, 18.0_f32.to_radians());
                        // Rotate `inward_axis` toward `+up_axis` (positive right-hand rotation around
                        // `left_axis = +X` maps `+Y -> +Z`, so `outward = -inward` pitches down away from nose).
                        let pitch_q = Quat::from_axis_angle(left_axis, pitch_rad);
                        let candidate = (pitch_q * inward_axis).normalize_or(inward_axis);
                        if candidate.dot(head_inward) > 0.7 {
                            inward_axis = candidate;
                        }
                    }
                }
            }

            let (rot, outward, inward) =
                build_corridor_basis_from_left_and_inward(left_axis, inward_axis);
            ResolvedLandmarkFrame {
                position_world: mouth_pos,
                rotation_world: rot,
                outward_normal_world: outward,
                inward_axis_world: inward,
                used_live_facial_bones: true,
            }
        }
        "face.nose_tip" => {
            let Some(nose_tf) = find_live_bone(bones, resolve_bone_id("@role:face.nose_tip")) else {
                return fallback_frame;
            };
            let pos = nose_tf.position_vec3();
            if !pos.is_finite() {
                return fallback_frame;
            }
            let (rot, outward, inward) = build_corridor_basis_from_left_and_inward(
                head_rot * Vec3::X,
                head_rot * Vec3::Y,
            );
            ResolvedLandmarkFrame {
                position_world: pos,
                rotation_world: rot,
                outward_normal_world: outward,
                inward_axis_world: inward,
                used_live_facial_bones: true,
            }
        }
        "face.jaw_hinge" => {
            let Some(jaw_tf) = find_live_bone(bones, resolve_bone_id("@role:face.jaw")) else {
                return fallback_frame;
            };
            let pos = jaw_tf.position_vec3();
            if !pos.is_finite() {
                return fallback_frame;
            }
            let (rot, outward, inward) = build_corridor_basis_from_left_and_inward(
                head_rot * Vec3::X,
                head_rot * Vec3::Y,
            );
            ResolvedLandmarkFrame {
                position_world: pos,
                rotation_world: rot,
                outward_normal_world: outward,
                inward_axis_world: inward,
                used_live_facial_bones: true,
            }
        }
        "pelvis.corridor_entry" => {
            let Some(pelvis_tf) = find_live_bone(bones, SKEL_PELVIS) else {
                return fallback_frame;
            };
            let pelvis_pos = pelvis_tf.position_vec3();
            if !pelvis_pos.is_finite() {
                return fallback_frame;
            }
            let pelvis_rot = pelvis_tf.rotation_quat();
            // Anchor lateral/vertical baseline to live hip midpoint when thighs are present.
            let anchor_base = match (
                find_live_bone(bones, SKEL_L_THIGH),
                find_live_bone(bones, SKEL_R_THIGH),
            ) {
                (Some(lt), Some(rt))
                    if lt.position_vec3().is_finite() && rt.position_vec3().is_finite() =>
                {
                    0.5 * (lt.position_vec3() + rt.position_vec3())
                }
                _ => pelvis_pos,
            };
            let anterior_m = (actor.skeleton.region_anterior_mm(Some("SKEL_Pelvis")) as f32
                / 1000.0)
                .clamp(0.055, 0.16);
            let local_entry = Vec3::new(0.0, -(anterior_m * 0.72), -0.025);
            let pos = anchor_base + pelvis_rot * local_entry;
            let inward = (pelvis_rot * Vec3::Y).normalize_or(Vec3::Y);
            let outward = -inward;
            ResolvedLandmarkFrame {
                position_world: pos,
                rotation_world: pelvis_rot,
                outward_normal_world: outward,
                inward_axis_world: inward,
                used_live_facial_bones: false,
            }
        }
        "hand.prop_socket_r" | "hand.prop_socket_l" => {
            let is_left = landmark.trim() == "hand.prop_socket_l";
            let (ph_id, hand_id, side_sign) = if is_left {
                (PH_L_HAND, SKEL_L_HAND, 1.0_f32)
            } else {
                (PH_R_HAND, SKEL_R_HAND, -1.0_f32)
            };
            if let Some(ph_tf) = find_live_bone(bones, ph_id) {
                let pos = ph_tf.position_vec3();
                if pos.is_finite() {
                    let rot = ph_tf.rotation_quat();
                    let inward = (rot * Vec3::Y).normalize_or(Vec3::Y);
                    return ResolvedLandmarkFrame {
                        position_world: pos,
                        rotation_world: rot,
                        outward_normal_world: -inward,
                        inward_axis_world: inward,
                        used_live_facial_bones: false,
                    };
                }
            }
            if let Some(hand_tf) = find_live_bone(bones, hand_id) {
                let hand_pos = hand_tf.position_vec3();
                if hand_pos.is_finite() {
                    let hand_rot = hand_tf.rotation_quat();
                    let hand_scale = (actor.skeleton.arm_span_mm as f32 / 1780.0).clamp(0.75, 1.30);
                    let pos = hand_pos
                        + hand_rot * (Vec3::new(side_sign * 0.050, -0.019, -0.049) * hand_scale);
                    let inward = (hand_rot * Vec3::Y).normalize_or(Vec3::Y);
                    return ResolvedLandmarkFrame {
                        position_world: pos,
                        rotation_world: hand_rot,
                        outward_normal_world: -inward,
                        inward_axis_world: inward,
                        used_live_facial_bones: false,
                    };
                }
            }
            fallback_frame
        }
        _ => fallback_frame,
    }
}

/// Resolve an open semantic landmark (`"face.mouth_center"`, `"pelvis.corridor_entry"`, or any
/// custom `[custom_landmarks.<name>]` declared in `profile`) into a world-space corridor frame.
///
/// Checks `profile.custom_landmarks` first (anchoring `offset_local_m`, `forward_local`, and
/// `up_local` onto live `parent_bone` in `world.bones_for(actor)`), and falls back cleanly to
/// [`resolve_semantic_landmark_world`] for the 6 built-in landmarks or `(fallback_pos, fallback_rot)`.
pub fn resolve_semantic_landmark_with_profile(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    landmark: &str,
    profile: Option<&ResolvedBodyProfile>,
    fallback_pos: Vec3,
    fallback_rot: Quat,
) -> ResolvedLandmarkFrame {
    resolve_semantic_landmark_with_profile_bones(
        world.bones_for(actor),
        actor,
        landmark,
        profile,
        fallback_pos,
        fallback_rot,
    )
}

/// Pre-IK variant of [`resolve_semantic_landmark_with_profile`] reading `world.pre_ik_bones_for(actor)`.
pub fn resolve_semantic_landmark_pre_ik_with_profile(
    world: &WorldSnapshot,
    actor: &ActorSnapshot,
    landmark: &str,
    profile: Option<&ResolvedBodyProfile>,
    fallback_pos: Vec3,
    fallback_rot: Quat,
) -> ResolvedLandmarkFrame {
    resolve_semantic_landmark_with_profile_bones(
        world.pre_ik_bones_for(actor),
        actor,
        landmark,
        profile,
        fallback_pos,
        fallback_rot,
    )
}

fn resolve_semantic_landmark_with_profile_bones(
    bones: &[(u16, TransformPod)],
    actor: &ActorSnapshot,
    landmark: &str,
    profile: Option<&ResolvedBodyProfile>,
    fallback_pos: Vec3,
    fallback_rot: Quat,
) -> ResolvedLandmarkFrame {
    let trimmed = landmark.trim();
    if let Some(custom) = profile.and_then(|bp| bp.custom_landmarks.get(trimmed)) {
        let parent_id = resolve_bone_id(&custom.parent_bone);
        if let Some(parent_tf) = find_live_bone(bones, parent_id) {
            let parent_pos = parent_tf.position_vec3();
            if parent_pos.is_finite() {
                let parent_rot = parent_tf.rotation_quat();
                let offset_local =
                    sanitize_vec3(Vec3::from_array(custom.offset_local_m), Vec3::ZERO);
                let pos_world = parent_pos + parent_rot * offset_local;

                let fwd_local = sanitize_vec3(Vec3::from_array(custom.forward_local), Vec3::NEG_Y)
                    .try_normalize()
                    .unwrap_or(Vec3::NEG_Y);
                let up_local = sanitize_vec3(Vec3::from_array(custom.up_local), Vec3::Z)
                    .try_normalize()
                    .unwrap_or(Vec3::Z);

                let outward_raw = (parent_rot * fwd_local).normalize_or(Vec3::NEG_Y);
                let inward_raw = -outward_raw;
                let up_world = (parent_rot * up_local).normalize_or(Vec3::Z);
                let left_raw = inward_raw.cross(up_world);
                let (rot, outward, inward) =
                    build_corridor_basis_from_left_and_inward(left_raw, inward_raw);

                if pos_world.is_finite() && rot.is_finite() {
                    return ResolvedLandmarkFrame {
                        position_world: pos_world,
                        rotation_world: rot,
                        outward_normal_world: outward,
                        inward_axis_world: inward,
                        used_live_facial_bones: crate::facial::is_facial_bone_name(
                            &custom.parent_bone,
                        ),
                    };
                }
            }
        }
    }

    resolve_semantic_landmark_from_bones(bones, actor, trimmed, fallback_pos, fallback_rot)
}

/// Evaluate the $C^1$-smooth pre-entry capture funnel weight over `depth_m in [-0.08 * scale, 0.0]`.
///
/// Returns `0.0` for `depth_m <= -0.08 * scale`, cubic smoothstep `u^2 * (3 - 2u)` inside the
/// pre-entry funnel (zero slope at both boundaries), and `1.0` for `depth_m >= 0.0`.
pub fn eval_pre_entry_funnel_weight(depth_m: f32, scale: f32) -> f32 {
    if !depth_m.is_finite() {
        return 0.0;
    }
    let s = if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 4.0)
    } else {
        1.0
    };
    if depth_m >= 0.0 {
        return 1.0;
    }
    let funnel_depth = (PRE_ENTRY_FUNNEL_DEPTH_M * s).max(1e-4);
    if depth_m <= -funnel_depth {
        return 0.0;
    }
    let u = (1.0 + depth_m / funnel_depth).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// Evaluate the smooth quadratic pre-entry funnel envelope radius at `depth_m`.
///
/// Meets `entry_radius_m` at `depth_m = 0.0` with exact $C^1$ tangent continuity (`dR/dd = 0`)
/// and flares quadratically to `2.5 * entry_radius_m` at `depth_m = -0.08 * scale`.
pub fn eval_pre_entry_funnel_radius(entry_radius_m: f32, depth_m: f32, scale: f32) -> f32 {
    let r_entry = sanitize_non_neg(entry_radius_m, 0.04).max(1e-4);
    if !depth_m.is_finite() || depth_m >= 0.0 {
        return r_entry;
    }
    let s = if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let funnel_depth = (PRE_ENTRY_FUNNEL_DEPTH_M * s).max(1e-4);
    let q = (-depth_m / funnel_depth).clamp(0.0, 1.0);
    r_entry * (1.0 + 1.5 * q * q)
}

/// Optional anisotropic elliptical pre-entry funnel, unilateral keep-out clearance hyperplane,
/// and viscoelastic entry-yield threshold configuration companion to [`CorridorGeometry`].
///
/// Defaults cleanly to isotropic circular legacy behavior when all fields are `0.0` / `None`,
/// preserving 100% compatibility with existing [`CorridorGeometry`] callers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CorridorFunnelConfig {
    /// Anisotropic elliptical opening half-axis along corridor local `X` in meters (`<= 0.0` falls back to `entry_radius_m`).
    pub entry_radius_x_m: f32,
    /// Anisotropic elliptical opening half-axis along corridor local `Z` in meters (`<= 0.0` falls back to `entry_radius_m`).
    pub entry_radius_z_m: f32,
    /// Outer pre-entry capture-funnel depth in meters (`<= 0.0` falls back to [`PRE_ENTRY_FUNNEL_DEPTH_M`]).
    pub funnel_depth_m: f32,
    /// Outer funnel flare multiplier at `-funnel_depth_m` (`< 1.0` falls back to `2.5`).
    pub funnel_flare_ratio: f32,
    /// Optional unilateral approach keep-out hyperplane unit normal in corridor-local space
    /// pointing INTO the permitted safe half-space (pushing probes away from rigid stops such as
    /// nose/chin, pubic symphysis, or sacrum).
    pub keep_out_normal_local: Option<[f32; 3]>,
    /// Minimum clearance distance (meters) from the keep-out hyperplane (`>= 0.0`).
    pub keep_out_clearance_m: f32,
    /// Normalized contact/push threshold (`0.0..=1.0`) smoothly gating light surface brush
    /// deflection vs. smooth cavity opening (`0.0` = immediate legacy entry).
    pub entry_yield_threshold: f32,
    /// Optional explicit radial capture radius in meters (`<= 0.0` = unconstrained legacy capture).
    /// Probes outside this radius while not yet engaged transition to [`CorridorCaptureState::Missed`]
    /// and never snap across gaps; once engaged, disengage hysteresis opens at `1.35 * radius`.
    pub radial_capture_radius_m: f32,
}

impl CorridorFunnelConfig {
    /// Build a [`CorridorFunnelConfig`] from a [`SocketSpec`] when any anisotropic/funnel/keep-out/yield
    /// field is authored, returning `None` for purely legacy isotropic sockets.
    pub fn from_socket_spec(spec: &SocketSpec) -> Option<Self> {
        let has_any = spec.entry_radius_x_m.is_some()
            || spec.entry_radius_z_m.is_some()
            || spec.funnel_depth_m.is_some()
            || spec.funnel_flare_ratio.is_some()
            || spec.keep_out_normal_local.is_some()
            || spec.keep_out_clearance_m.is_some()
            || spec.entry_yield_threshold.is_some()
            || spec.radial_capture_radius_m.is_some();
        has_any.then(|| Self::from_socket_spec_or_default(spec))
    }

    /// Build a [`CorridorFunnelConfig`] from a [`SocketSpec`], defaulting unset fields to legacy zero/None.
    pub fn from_socket_spec_or_default(spec: &SocketSpec) -> Self {
        Self {
            entry_radius_x_m: spec.entry_radius_x_m.unwrap_or(0.0),
            entry_radius_z_m: spec.entry_radius_z_m.unwrap_or(0.0),
            funnel_depth_m: spec.funnel_depth_m.unwrap_or(0.0),
            funnel_flare_ratio: spec.funnel_flare_ratio.unwrap_or(0.0),
            keep_out_normal_local: spec.keep_out_normal_local,
            keep_out_clearance_m: spec.keep_out_clearance_m.unwrap_or(0.0),
            entry_yield_threshold: spec.entry_yield_threshold.unwrap_or(0.0),
            radial_capture_radius_m: spec.radial_capture_radius_m.unwrap_or(0.0),
        }
    }

    /// Returns `true` when every field falls back to legacy isotropic circular corridor behavior.
    #[inline]
    pub fn is_legacy_isotropic(&self) -> bool {
        (!self.entry_radius_x_m.is_finite() || self.entry_radius_x_m <= 1e-6)
            && (!self.entry_radius_z_m.is_finite() || self.entry_radius_z_m <= 1e-6)
            && (!self.funnel_depth_m.is_finite() || self.funnel_depth_m <= 1e-6)
            && (!self.funnel_flare_ratio.is_finite() || self.funnel_flare_ratio < 1.0)
            && self.keep_out_normal_local.is_none()
            && (!self.entry_yield_threshold.is_finite() || self.entry_yield_threshold <= 1e-6)
            && (!self.radial_capture_radius_m.is_finite() || self.radial_capture_radius_m <= 1e-6)
    }

    /// Resolve scaled anisotropic elliptical half-axes `(rx_m, rz_m)`, falling back to `fallback_entry_r_m`.
    pub fn resolved_radii_m(&self, fallback_entry_r_m: f32, scale: f32) -> (f32, f32) {
        let fb = sanitize_non_neg(fallback_entry_r_m, 0.04).max(1e-4);
        let s = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let rx = if self.entry_radius_x_m.is_finite() && self.entry_radius_x_m > 1e-6 {
            (self.entry_radius_x_m * s).max(1e-4)
        } else {
            fb
        };
        let rz = if self.entry_radius_z_m.is_finite() && self.entry_radius_z_m > 1e-6 {
            (self.entry_radius_z_m * s).max(1e-4)
        } else {
            fb
        };
        (rx, rz)
    }

    /// Resolve effective pre-entry funnel depth in meters (scaled by `scale`).
    pub fn resolved_funnel_depth_m(&self, scale: f32) -> f32 {
        let s = if scale.is_finite() && scale > 0.0 {
            scale.clamp(0.25, 4.0)
        } else {
            1.0
        };
        let base = if self.funnel_depth_m.is_finite() && self.funnel_depth_m > 1e-5 {
            self.funnel_depth_m
        } else {
            PRE_ENTRY_FUNNEL_DEPTH_M
        };
        (base * s).max(1e-4)
    }

    /// Resolve effective outer flare ratio (`>= 1.0`, default `2.5`).
    pub fn resolved_flare_ratio(&self) -> f32 {
        if self.funnel_flare_ratio.is_finite() && self.funnel_flare_ratio >= 1.0 {
            self.funnel_flare_ratio.clamp(1.0, 8.0)
        } else {
            2.5
        }
    }
}

/// Evaluate $C^1$-smooth pre-entry funnel weight over `depth_m in [-funnel_depth_m, 0.0]`.
pub fn eval_pre_entry_funnel_weight_with_depth(depth_m: f32, funnel_depth_m: f32) -> f32 {
    if !depth_m.is_finite() {
        return 0.0;
    }
    if depth_m >= 0.0 {
        return 1.0;
    }
    let fd = if funnel_depth_m.is_finite() && funnel_depth_m > 1e-4 {
        funnel_depth_m
    } else {
        PRE_ENTRY_FUNNEL_DEPTH_M
    };
    if depth_m <= -fd {
        return 0.0;
    }
    let u = (1.0 + depth_m / fd).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// Evaluate the flared elliptical cross-section half-axes `(rx(d), rz(d))` at `depth_m` across
/// `[-funnel_depth_m, 0.0]` with exact $C^1$ tangent continuity (`dR/dd = 0`) at `depth_m = 0.0`.
pub fn eval_elliptical_funnel_radii(
    rx_entry_m: f32,
    rz_entry_m: f32,
    depth_m: f32,
    funnel_depth_m: f32,
    flare_ratio: f32,
) -> (f32, f32) {
    let rx0 = sanitize_non_neg(rx_entry_m, 0.04).max(1e-4);
    let rz0 = sanitize_non_neg(rz_entry_m, 0.04).max(1e-4);
    if !depth_m.is_finite() || depth_m >= 0.0 {
        return (rx0, rz0);
    }
    let fd = if funnel_depth_m.is_finite() && funnel_depth_m > 1e-4 {
        funnel_depth_m
    } else {
        PRE_ENTRY_FUNNEL_DEPTH_M
    };
    let flare_max = if flare_ratio.is_finite() && flare_ratio >= 1.0 {
        flare_ratio.clamp(1.0, 8.0)
    } else {
        2.5
    };
    let q = (-depth_m / fd).clamp(0.0, 1.0);
    let flare = 1.0 + (flare_max - 1.0) * q * q;
    (rx0 * flare, rz0 * flare)
}

/// Evaluate normalized elliptical radial distance `sqrt((dx/rx)^2 + (dz/rz)^2)`.
///
/// Returns `<= 1.0` inside the ellipse and `> 1.0` outside.
#[inline]
pub fn eval_elliptical_radial_norm(dx: f32, dz: f32, rx: f32, rz: f32) -> f32 {
    let safe_rx = sanitize_non_neg(rx, 0.04).max(1e-4);
    let safe_rz = sanitize_non_neg(rz, 0.04).max(1e-4);
    let nx = if dx.is_finite() { dx / safe_rx } else { 0.0 };
    let nz = if dz.is_finite() { dz / safe_rz } else { 0.0 };
    let sq = nx * nx + nz * nz;
    if sq.is_finite() { sq.sqrt() } else { 0.0 }
}

/// Evaluate smooth unilateral keep-out hyperplane deflection in corridor-local coordinates.
///
/// `keep_out_normal_local` points INTO the permitted safe half-space. Whenever `pos_local.dot(n)`
/// drops below `keep_out_clearance_m`, returns a $C^1$-smooth deflection vector along `+n` keeping
/// the probe clear of rigid anatomical obstructions (nose/chin, pubis, sacrum). Returns
/// [`Vec3::ZERO`] strictly everywhere on the safe side (`pos_local.dot(n) >= keep_out_clearance_m`).
pub fn eval_keep_out_deflection(
    pos_local: Vec3,
    keep_out_normal_local: [f32; 3],
    keep_out_clearance_m: f32,
) -> Vec3 {
    if !pos_local.is_finite() {
        return Vec3::ZERO;
    }
    let raw_n = Vec3::from_array(keep_out_normal_local);
    if !raw_n.is_finite() || raw_n.length_squared() <= 1e-8 {
        return Vec3::ZERO;
    }
    let n = raw_n.normalize();
    let clearance = sanitize_non_neg(keep_out_clearance_m, 0.0).clamp(0.0, 0.25);
    let signed_clear = pos_local.dot(n);
    if !signed_clear.is_finite() || signed_clear >= clearance {
        return Vec3::ZERO;
    }
    let raw_pen = clearance - signed_clear;
    let soft_band = (clearance * 0.25).clamp(0.002, 0.010);
    let u = (raw_pen / soft_band).clamp(0.0, 1.0);
    let smooth = u * u * (3.0 - 2.0 * u);
    n * (raw_pen * smooth)
}

/// Evaluate smooth $C^1$ viscoelastic entry-yield gate in `[0.0, 1.0]`.
///
/// - When `entry_yield_threshold <= 0.0`: returns `1.0` (immediate legacy entry).
/// - Below threshold: smoothly stays near `0.0` (light surface brush / tangential glide).
/// - Above threshold: transitions smoothly to `1.0` (cavity yields open).
#[inline]
pub fn eval_entry_yield_gate(normalized_push: f32, entry_yield_threshold: f32) -> f32 {
    if !entry_yield_threshold.is_finite() || entry_yield_threshold <= 1e-5 {
        return 1.0;
    }
    if !normalized_push.is_finite() || normalized_push <= 0.0 {
        return 0.0;
    }
    let thr = entry_yield_threshold.clamp(0.0, 1.0);
    let edge0 = (thr * 0.5).max(0.0);
    let edge1 = (thr * 1.5).max(edge0 + 0.05);
    let t = ((normalized_push - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Compute framerate-independent XPBD compliance radial centering stiffness
/// `k = 1 / (1 + alpha / dt^2)` derived from [`CorridorBiomechanics::firmness`].
pub fn compute_xpbd_radial_stiffness(firmness: f32, dt: f32) -> f32 {
    let f = if firmness.is_finite() {
        firmness.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let safe_dt = if dt.is_finite() && dt > 1e-6 {
        dt.clamp(1e-4, 0.25)
    } else {
        1.0 / 60.0
    };
    let alpha = (1.0 - f) * (1.0 - f) * 2.0e-4;
    let alpha_tilde = alpha / (safe_dt * safe_dt);
    (1.0 / (1.0 + alpha_tilde)).clamp(0.05, 1.0)
}

/// Bone-anchored interior waypoint along a contact corridor (`[[depth_waypoints]]`),
/// used to construct a piecewise Cubic Hermite spline in corridor-local space.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DepthWaypoint {
    /// Depth along corridor axis in meters (`>= 0.0`).
    pub depth_m: f32,
    /// Optional anchor bone on the corridor owner (defaults to socket `parent_bone`).
    #[serde(default)]
    pub bone: Option<String>,
    /// Local offset `[x, y, z]` in meters relative to anchor bone or corridor entry frame.
    #[serde(default)]
    pub offset_local: [f32; 3],
    /// Optional local inward tangent direction (defaults to smoothed Catmull-Rom / `+Y`).
    #[serde(default)]
    pub tangent_local: Option<[f32; 3]>,
    /// Optional corridor cross-sectional radius in meters at this waypoint.
    #[serde(default)]
    pub radius_m: Option<f32>,
    /// Optional corner smoothing factor (`0.0..=1.9`, default `1.0`) scaling Hermite tangent
    /// handles (`0.0` = sharp linear turn, `1.0..=1.9` = wide smooth arc).
    #[serde(default)]
    pub corner_smoothing: Option<f32>,
    /// Internal runtime flag: when `true`, `offset_local` already stores the full corridor-local
    /// position `(x, y, z)` resolved from an anchor bone (skipping `d + off.y`).
    #[serde(skip)]
    pub pre_resolved_corridor_local: bool,
}

fn default_half() -> f32 {
    0.5
}

fn default_friction() -> f32 {
    0.35
}

fn default_responsiveness() -> f32 {
    0.6
}

/// 3-knob high-level biomechanical defaults (`0.0..=1.0`) replacing 200-line INI boilerplate.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CorridorBiomechanics {
    /// Tissue firmness (`0.0` = very soft/compliant, `1.0` = firm/resilient).
    #[serde(default = "default_half")]
    pub firmness: f32,
    /// Surface friction (`0.0` = slick/gliding, `1.0` = high-drag/grippy).
    #[serde(default = "default_friction")]
    pub friction: f32,
    /// Dynamic responsiveness (`0.0` = slow/languid, `1.0` = crisp/immediate).
    #[serde(default = "default_responsiveness")]
    pub responsiveness: f32,
}

impl Default for CorridorBiomechanics {
    fn default() -> Self {
        Self {
            firmness: default_half(),
            friction: default_friction(),
            responsiveness: default_responsiveness(),
        }
    }
}

/// Concrete low-level corridor & spring parameters derived automatically from [`CorridorBiomechanics`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DerivedCorridorTuning {
    pub compliance: f32,
    pub spring_freq_hz: f32,
    pub spring_damping: f32,
    pub stroke_drag: f32,
    pub stroke_follow_through: f32,
    pub aim_angle_deg: f32,
    pub hold_aim_angle_deg: f32,
    pub max_squish_mm: f32,
}

impl CorridorBiomechanics {
    pub fn sanitized(self) -> Self {
        let cu = |v: f32, fb: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { fb };
        Self {
            firmness: cu(self.firmness, 0.5),
            friction: cu(self.friction, 0.35),
            responsiveness: cu(self.responsiveness, 0.6),
        }
    }

    /// Derive physically coherent low-level compliance, spring frequency/damping, drag,
    /// follow-through, and angular hysteresis cone limits from the 3 authoring knobs.
    pub fn to_derived_tuning(self) -> DerivedCorridorTuning {
        let b = self.sanitized();
        let compliance = 0.85 - 0.65 * b.firmness; // 0.85 (soft) .. 0.20 (firm)
        let spring_freq_hz = 2.4 + 4.8 * b.firmness + 1.2 * b.responsiveness; // 2.4 .. 8.4 Hz
        let spring_damping = 0.38 + 0.52 * b.friction + 0.12 * (1.0 - b.responsiveness); // 0.38 .. 1.02
        let stroke_drag = 0.08 + 0.72 * b.friction; // 0.08 .. 0.80
        let stroke_follow_through = 0.15 + 0.65 * b.responsiveness * (1.0 - 0.45 * b.friction);
        let aim_angle_deg = 22.0 - 8.0 * b.firmness; // 14 .. 22 deg entry cone
        let hold_aim_angle_deg = aim_angle_deg + 10.0 + 8.0 * (1.0 - b.firmness); // strictly > aim_angle_deg
        let max_squish_mm = 26.0 - 18.0 * b.firmness; // 26 mm .. 8 mm
        DerivedCorridorTuning {
            compliance,
            spring_freq_hz,
            spring_damping,
            stroke_drag,
            stroke_follow_through,
            aim_angle_deg,
            hold_aim_angle_deg,
            max_squish_mm,
        }
    }
}

/// Angular hysteresis cone-locking configuration (`aim_angle_deg < hold_aim_angle_deg`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CorridorConeHysteresisConfig {
    /// Maximum approach angle (degrees) required to initially acquire cone lock.
    pub aim_angle_deg: f32,
    /// Wider angular hold tolerance (degrees) once locked; must satisfy `hold_aim_angle_deg > aim_angle_deg`.
    pub hold_aim_angle_deg: f32,
    /// Optional approach-hemisphere guard (degrees, `0..=180`). When `Some(deg)`, rejects
    /// rear-hemisphere captures where angle between `-corridor_inward_world` and
    /// `(probe_base_pos - corridor_pos)` exceeds `deg`.
    #[serde(default)]
    pub approach_angle_deg: Option<f32>,
}

impl Default for CorridorConeHysteresisConfig {
    fn default() -> Self {
        Self {
            aim_angle_deg: 18.0,
            hold_aim_angle_deg: 32.0,
            approach_angle_deg: Some(120.0),
        }
    }
}

/// Hand-grip conforming configuration modeling skin drag and reversal follow-through.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HandGripConformingConfig {
    /// Skin drag coefficient (`0.0..=1.0`) pulling gripped tissue along stroke velocity.
    pub stroke_drag: f32,
    /// Inertial follow-through coefficient (`0.0..=1.0`) at stroke reversals.
    pub stroke_follow_through: f32,
    /// Maximum tangential/axial grip offset in meters (default `0.035 m`).
    pub max_offset_m: f32,
}

impl Default for HandGripConformingConfig {
    fn default() -> Self {
        Self {
            stroke_drag: 0.35,
            stroke_follow_through: 0.40,
            max_offset_m: 0.035,
        }
    }
}

/// Stateful per-corridor angular cone hysteresis, hand-grip follow-through, velocity smoothing,
/// sliding foley debounce, and peak-depth impact tracker.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CorridorHysteresisState {
    pub cone_locked: bool,
    pub cone_blend: f32,
    pub eff_w_smooth: f32,
    /// Last non-zero unattenuated corridor position correction (world meters) held during
    /// smooth effector fade-out so `target_world` never jumps when `approach_weight` hits zero.
    pub last_full_pos_corr_world: [f32; 3],
    /// Axial pre-entry reach assist (meters along inward axis) applied on the previous tick for
    /// limb-mounted probes, subtracted from live post-IK bone positions so withdrawal never latches.
    pub last_applied_axial_assist_m: f32,
    pub grip_follow_through_m: f32,
    pub grip_follow_through_vel: f32,
    pub prev_axial_vel_mps: f32,
    /// Exponentially smoothed axial velocity in m/s (`tau ~ 0.045s`).
    pub smoothed_axial_vel_mps: f32,
    /// Hysteretic sliding state (activates at `>= 0.06 m/s`, deactivates after `<= 0.025 m/s` for `>= 0.12s`).
    pub is_sliding: bool,
    /// Accumulated dwell duration below the sliding stop threshold (seconds).
    pub slide_stop_grace_sec: f32,
    /// Cooldown timer preventing duplicate impact triggers within `0.15s`.
    pub impact_cooldown_sec: f32,
    /// Peak inward axial velocity observed during the current inward thrust stroke (m/s).
    pub peak_inward_vel_mps: f32,
    /// Whether the active stroke was moving inward prior to peak reversal or bottom-out.
    pub stroke_was_inward: bool,
    /// Exponentially smoothed corridor-local target position for the 6-DoF corridor effector.
    /// Stored in the receiver corridor's frame so moving heads/pelvises incur zero world-space lag.
    pub smoothed_target_tip_world: Option<[f32; 3]>,
    /// Exponentially smoothed corridor-local target rotation for the 6-DoF corridor effector.
    pub smoothed_target_rot_world: Option<[f32; 4]>,
    /// Previous smoothed additive local rotation applied to cooperative secondary bone (`Neck_1`/`Spine0`).
    pub smoothed_coop_sec_rot: Option<[f32; 4]>,
    /// Previous smoothed additive local rotation applied to cooperative primary bone (`Head`/`Pelvis`).
    pub smoothed_coop_pri_rot: Option<[f32; 4]>,
    /// Explicit capture/engagement hysteresis state (`Missed` -> `Approaching` -> `Engaged` -> `Disengaged`).
    pub capture_state: CorridorCaptureState,
}

impl CorridorHysteresisState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Resolved hand-grip conforming displacement and strain telemetry.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct HandGripConformingOutput {
    pub grip_offset_world: Vec3,
    pub drag_offset_m: f32,
    pub follow_through_offset_m: f32,
}

/// Optional extended corridor solve inputs (waypoints, hysteresis cone, hand-grip, 3-knob biomechanics,
/// explicit oriented probe axis, and rigid-prop taper radii).
#[derive(Debug, Clone, Default)]
pub struct CorridorExtendedOptions<'a> {
    /// Corridor-local resolved spline waypoints (ordered by `depth_m`).
    pub waypoints: &'a [DepthWaypoint],
    /// Optional explicit angular hysteresis cone (`aim_angle_deg < hold_aim_angle_deg`).
    pub cone_hysteresis: Option<CorridorConeHysteresisConfig>,
    /// Optional hand-grip drag + follow-through config.
    pub hand_grip: Option<HandGripConformingConfig>,
    /// Optional 3-knob biomechanical defaults filling unspecified hysteresis/hand-grip values.
    pub biomechanics: Option<CorridorBiomechanics>,
    /// Uniform parent scale factor (clamped to `[0.25, 4.0]`).
    pub parent_scale: f32,
    /// Optional explicit oriented probe insertion axis in world space (e.g. canonical socket `+Y`
    /// rotated by `probe_base_rot`), overriding the base-to-tip chord during cone alignment.
    pub probe_axis_world: Option<Vec3>,
    /// Optional depth-varying taper radii in meters (`index 0` = base/widest -> `last` = tip/cap)
    /// for rigid props or probes that do not define `chain_bones`.
    pub probe_segment_radii_m: &'a [f32],
    /// Optional `.bsdf` cavity signed-distance grid + parent-bone world transform for real-time
    /// lumen-radius refinement and tissue-wall keep-in projection (Tier 1 Body Contract).
    pub corridor_sdf: Option<(&'a crate::local_sdf::LocalSdfGrid, TransformPod)>,
}

/// Extended corridor output bundling base [`CorridorSolveOutput`] with cone lock, hand-grip, and
/// `.bsdf` lumen/clearance telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorExtendedOutput {
    pub base: CorridorSolveOutput,
    pub approach_weight: f32,
    pub cone_locked: bool,
    pub effective_cone_limit_deg: f32,
    pub hand_grip: HandGripConformingOutput,
    /// `true` when a `.bsdf` [`crate::local_sdf::LocalSdfGrid`] was sampled during this corridor solve.
    pub sdf_sampled: bool,
    /// Signed clearance (`tip_sdf - probe_radius`, meters) from `.bsdf` cavity walls when sampled.
    pub sdf_clearance_m: Option<f32>,
    /// Positive lumen radius (meters) measured at the current depth from `.bsdf` when sampled.
    pub sdf_lumen_radius_m: Option<f32>,
}

/// Tapered probe cross-section specification ordered from distal tip (`s = 0`)
/// to proximal base (`s = probe_length_m`) for dynamic entry-rim radius tracking
/// and hard axial shoulder-stop clamping.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TaperedProbeSpec<'a> {
    pub segment_radii_tip_to_base_m: &'a [f32],
    pub probe_length_m: f32,
    pub max_safe_dilation_m: Option<f32>,
}

/// Output from [`solve_corridor_contact_tapered`], bundling [`CorridorExtendedOutput`]
/// with the active entry-rim radius, shoulder-stop engagement flag, and effective depth cap.
#[derive(Debug, Clone, PartialEq)]
pub struct TaperedCorridorOutput {
    pub base: CorridorExtendedOutput,
    pub rim_radius_at_entry_m: f32,
    pub shoulder_stop_engaged: bool,
    pub effective_max_depth_m: f32,
}

/// Sample piecewise-linear tapered probe radius (meters) at axial distance `station_from_tip_m`
/// along `[0, probe_length_m]`, where `radii_tip_to_base` runs from tip (`index 0`) to base (`last`).
///
/// Returns `None` when `radii_tip_to_base` is empty, `station_from_tip_m` is non-finite, or
/// a multi-station profile has non-positive/non-finite `probe_length_m`.
pub fn sample_tapered_probe_radius_at_station(
    radii_tip_to_base: &[f32],
    probe_length_m: f32,
    station_from_tip_m: f32,
) -> Option<f32> {
    if radii_tip_to_base.is_empty() || !station_from_tip_m.is_finite() {
        return None;
    }
    if radii_tip_to_base.len() == 1 {
        let r = radii_tip_to_base[0];
        return (r.is_finite() && r >= 0.0).then_some(r);
    }
    if !probe_length_m.is_finite() || probe_length_m <= 1e-6 {
        return None;
    }
    let u = (station_from_tip_m / probe_length_m).clamp(0.0, 1.0);
    let max_idx = (radii_tip_to_base.len() - 1) as f32;
    let idx_f = (u * max_idx).clamp(0.0, max_idx);
    let i0 = (idx_f.floor() as usize).min(radii_tip_to_base.len() - 1);
    let i1 = (i0 + 1).min(radii_tip_to_base.len() - 1);
    let frac = (idx_f - i0 as f32).clamp(0.0, 1.0);
    let r0 = sanitize_non_neg(radii_tip_to_base[i0], 0.0);
    let r1 = sanitize_non_neg(radii_tip_to_base[i1], 0.0);
    Some(r0 + (r1 - r0) * frac)
}

/// Find the smallest axial station `s in [0, probe_length_m]` where linear interpolation of
/// `radii_tip_to_base` crosses above `max_safe_dilation_m`.
///
/// Returns `Some(0.0)` if the probe is already wider than `max_safe_dilation_m` at the tip
/// (or begins increasing past it at `s = 0`), and `None` if it never exceeds `max_safe_dilation_m`.
pub fn compute_tapered_shoulder_stop_depth(
    radii_tip_to_base: &[f32],
    probe_length_m: f32,
    max_safe_dilation_m: f32,
) -> Option<f32> {
    if radii_tip_to_base.is_empty() || !max_safe_dilation_m.is_finite() {
        return None;
    }
    let safe_limit = max_safe_dilation_m.max(0.0);
    let r_tip = sanitize_non_neg(radii_tip_to_base[0], 0.0);
    if r_tip > safe_limit {
        return Some(0.0);
    }
    let n = radii_tip_to_base.len();
    if n == 1 || !probe_length_m.is_finite() || probe_length_m <= 1e-6 {
        return None;
    }
    let seg_len = probe_length_m / (n - 1) as f32;
    for i in 0..(n - 1) {
        let r0 = sanitize_non_neg(radii_tip_to_base[i], 0.0);
        let r1 = sanitize_non_neg(radii_tip_to_base[i + 1], 0.0);
        let s0 = i as f32 * seg_len;
        if r0 > safe_limit {
            return Some(s0.clamp(0.0, probe_length_m));
        }
        if r0 <= safe_limit && r1 > safe_limit {
            let span = (r1 - r0).max(1e-8);
            let frac = ((safe_limit - r0) / span).clamp(0.0, 1.0);
            return Some((s0 + frac * seg_len).clamp(0.0, probe_length_m));
        }
    }
    None
}

/// Evaluate a 2-point Cubic Hermite spline segment `(p0, m0) -> (p1, m1)` at `t in [0, 1]`,
/// returning `(position, unit_tangent)`.
pub fn eval_cubic_hermite(p0: Vec3, m0: Vec3, p1: Vec3, m1: Vec3, t: f32) -> (Vec3, Vec3) {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    let t2 = t * t;
    let t3 = t2 * t;

    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    let pos = p0 * h00 + m0 * h10 + p1 * h01 + m1 * h11;

    let dh00 = 6.0 * t2 - 6.0 * t;
    let dh10 = 3.0 * t2 - 4.0 * t + 1.0;
    let dh01 = -6.0 * t2 + 6.0 * t;
    let dh11 = 3.0 * t2 - 2.0 * t;
    let deriv = p0 * dh00 + m0 * dh10 + p1 * dh01 + m1 * dh11;
    let tangent = deriv
        .try_normalize()
        .or_else(|| (p1 - p0).try_normalize())
        .unwrap_or(Vec3::Y);
    (pos, tangent)
}

/// Geometric definition of a cylindrical/curved contact corridor in its own
/// local frame (origin at entry `0`, inward axis `+Y`, radial plane `X/Z`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CorridorGeometry {
    pub entry_radius_m: f32,
    pub min_depth_m: f32,
    pub max_depth_m: f32,
    pub curve_bend_deg: [f32; 2],
    pub max_cone_deg: f32,
}

/// Optional multi-bone chain attached to the probe for spline conformance.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ChainProbeGeometry {
    pub chain_bone_ids: Vec<u16>,
    pub segment_radii_m: Vec<f32>,
    pub max_bend_per_joint_deg: f32,
    /// Optional per-segment lengths in meters (`index 0` = base -> `last` = tip). When non-empty,
    /// enables progressive depth-aware chain conformance where each segment tracks the spline at
    /// its own physical depth.
    #[serde(default)]
    pub segment_lengths_m: Vec<f32>,
    /// Optional progressive bend-cone ramp (degrees) added linearly from base (`0.0`) to tip
    /// (`bend_cone_range_deg`) on top of `max_bend_per_joint_deg`.
    #[serde(default)]
    pub bend_cone_range_deg: f32,
}

/// Explicit capture hysteresis state for a contact corridor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorridorCaptureState {
    #[default]
    Missed,
    Approaching,
    Engaged,
    Disengaged,
}

/// Frame-level contact diagnostics emitted by [`solve_corridor_contact`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CorridorContactTelemetry {
    pub depth_m: f32,
    pub normalized_depth: f32,
    pub radial_offset_m: [f32; 2],
    pub radial_strain: f32,
    pub axial_velocity_mps: f32,
    pub entry_contact: bool,
    /// Cross-sectional radius (meters) of the probe currently at the corridor entry plane
    /// (tip/last radius while approaching `depth_m < 0.0`, interpolated along taper radii as
    /// `normalized_depth` increases).
    #[serde(default)]
    pub effective_probe_radius_m: f32,
    /// Smooth anticipatory radial strain `(effective_probe_radius_m / effective_corridor_radius) * approach_weight`
    /// ramping continuously across the approach capture funnel before lip touch (`depth_m == 0.0`)
    /// and tracking tapered cross-sectional strain during insertion.
    #[serde(default)]
    pub anticipated_radial_strain: f32,
    /// Exponentially smoothed axial velocity in m/s (`tau ~ 0.045s`).
    #[serde(default)]
    pub smoothed_axial_vel_mps: f32,
    /// Hysteretic sliding foley state (`true` when actively sliding with debounce against apex flicker).
    #[serde(default)]
    pub is_sliding: bool,
    /// Signed axial tissue drag displacement (meters) driven by stroke velocity and skin friction.
    #[serde(default)]
    pub stroke_drag_m: f32,
    /// Inertial follow-through overshoot displacement (meters) on stroke reversals.
    #[serde(default)]
    pub follow_through_m: f32,
    /// Smooth sliding friction/rub intensity (`0.0..=1.0`) combining `entry_contact`, `radial_strain`,
    /// and `|smoothed_axial_vel_mps|`.
    #[serde(default)]
    pub rub_intensity: f32,
    /// One-shot stroke impact impulse (`0.0..=1.0`) firing at inward peak-depth reversal or
    /// max-depth bottom-out with cooldown gating.
    #[serde(default)]
    pub impact_impulse: f32,
    /// Smooth deep-corridor bulge driver factor (`0.0..=1.5`) ramping over `normalized_depth in [0.35, 1.0]`
    /// scaled by `radial_strain` while in `entry_contact`.
    #[serde(default)]
    pub deep_bulge_factor: f32,
    /// Explicit capture/engagement hysteresis state (`missed`, `approaching`, `engaged`, `disengaged`).
    #[serde(default)]
    pub capture_state: CorridorCaptureState,
}

/// Candidate corridor evaluated during multi-corridor aim-weighted arbitration
/// ([`select_best_corridor`]).
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorCandidate<'a> {
    pub id: &'a str,
    pub corridor_world: TransformPod,
    pub corridor: CorridorGeometry,
    pub approach_angle_deg: f32,
    pub aim_angle_deg: f32,
    pub hold_aim_angle_deg: f32,
}

/// Tuning parameters for multi-corridor aim-weighted selection ([`select_best_corridor`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CorridorSelectionConfig {
    pub detection_angle_deg: f32,
    pub detection_margin_m: f32,
    pub aim_weight: f32,
    pub lock_bonus: f32,
}

impl Default for CorridorSelectionConfig {
    fn default() -> Self {
        Self {
            detection_angle_deg: 100.0,
            detection_margin_m: 0.06,
            aim_weight: 2.5,
            lock_bonus: 0.25,
        }
    }
}

/// Deterministic winner and diagnostic angles produced by [`select_best_corridor`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CorridorSelectionResult {
    pub selected_id: Option<String>,
    pub score: f32,
    pub aim_angle_deg: f32,
    pub approach_angle_deg: f32,
    pub depth_m: f32,
}

/// Inputs to [`solve_corridor_contact`].
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorSolveInput {
    pub corridor_world: TransformPod,
    pub corridor: CorridorGeometry,
    pub probe_base_world: TransformPod,
    pub probe_tip_world: Vec3,
    pub probe_radius_m: f32,
    pub chain: Option<ChainProbeGeometry>,
    pub prev_depth_m: Option<f32>,
    pub dt: f32,
    pub probe_yield: f32,
    pub corridor_yield: f32,
}

/// Clean geometric target for pre-IK 6-DoF effector driving, strictly decoupled from
/// soft-tissue compliance (`xpbd_k`, `cavity_u`, radial strain, and recoil morphs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KinematicsTarget {
    pub centerline_world: Vec3,
    pub tangent_world: Vec3,
    pub target_rot_world: Quat,
    pub kinematic_weight: f32,
    pub is_engaged: bool,
}

impl Default for KinematicsTarget {
    fn default() -> Self {
        Self {
            centerline_world: Vec3::ZERO,
            tangent_world: Vec3::Y,
            target_rot_world: Quat::IDENTITY,
            kinematic_weight: 0.0,
            is_engaged: false,
        }
    }
}

/// Outputs from [`solve_corridor_contact`].
#[derive(Debug, Clone, PartialEq)]
pub struct CorridorSolveOutput {
    pub probe_position_correction_world: Vec3,
    pub corridor_position_correction_world: Vec3,
    pub probe_target_rot_world: Quat,
    pub corridor_target_rot_world: Quat,
    pub clamped_depth_m: f32,
    pub chain_bone_overrides: Vec<BonePoseOverride>,
    pub telemetry: CorridorContactTelemetry,
    pub kinematics_target: KinematicsTarget,
}

fn sanitize_vec3(v: Vec3, fallback: Vec3) -> Vec3 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn sanitize_non_neg(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.max(0.0)
    } else {
        fallback
    }
}

fn normalize_yield_weights(yield_a: f32, yield_b: f32) -> (f32, f32) {
    let ya = sanitize_non_neg(yield_a, 0.0);
    let yb = sanitize_non_neg(yield_b, 0.0);
    let sum = ya + yb;
    if !sum.is_finite() || sum <= 1e-8 {
        (0.5, 0.5)
    } else {
        (ya / sum, yb / sum)
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_cone_alignment(
    probe_axis_world: Vec3,
    corridor_inward_world: Vec3,
    probe_base_rot: Quat,
    corridor_rot: Quat,
    max_cone_deg: f32,
    probe_yield: f32,
    corridor_yield: f32,
    approach_weight: f32,
) -> (Quat, Quat) {
    if approach_weight <= 1e-6 {
        return (probe_base_rot, corridor_rot);
    }
    let max_cone_rad = sanitize_non_neg(max_cone_deg, 0.0).to_radians();
    let dot = probe_axis_world.dot(corridor_inward_world).clamp(-1.0, 1.0);
    let angle_rad = dot.acos();

    if !angle_rad.is_finite() || angle_rad <= max_cone_rad {
        return (probe_base_rot, corridor_rot);
    }

    let excess_rad = (angle_rad - max_cone_rad) * approach_weight.clamp(0.0, 1.0);
    let cross = probe_axis_world.cross(corridor_inward_world);
    let axis = if cross.length_squared() > 1e-8 {
        cross.normalize()
    } else {
        let ortho = if corridor_inward_world.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Z
        };
        corridor_inward_world
            .cross(ortho)
            .try_normalize()
            .unwrap_or(Vec3::Z)
    };

    let (wa, wb) = normalize_yield_weights(probe_yield, corridor_yield);
    let probe_rot_delta = Quat::from_axis_angle(axis, excess_rad * wa);
    let corridor_rot_delta = Quat::from_axis_angle(axis, -excess_rad * wb);

    (
        (probe_rot_delta * probe_base_rot).normalize(),
        (corridor_rot_delta * corridor_rot).normalize(),
    )
}

fn interpolate_probe_radius(
    explicit_radii: &[f32],
    chain: Option<&ChainProbeGeometry>,
    normalized_depth: f32,
    fallback_radius: f32,
) -> f32 {
    let radii = if !explicit_radii.is_empty() {
        explicit_radii
    } else if let Some(chain_radii) = chain
        .map(|c| c.segment_radii_m.as_slice())
        .filter(|r| !r.is_empty())
    {
        chain_radii
    } else {
        return fallback_radius;
    };
    if radii.len() == 1 {
        return sanitize_non_neg(radii[0], fallback_radius);
    }
    // `segment_radii_m` runs base (index 0) -> tip (last index).
    // At shallow depth (`normalized_depth = 0.0`) the tip sits at entry;
    // at full depth (`normalized_depth = 1.0`) the base reaches entry.
    let max_idx = (radii.len() - 1) as f32;
    let idx_f = (max_idx * (1.0 - normalized_depth.clamp(0.0, 1.0))).clamp(0.0, max_idx);
    let i0 = (idx_f.floor() as usize).min(radii.len() - 1);
    let i1 = (i0 + 1).min(radii.len() - 1);
    let frac = (idx_f - i0 as f32).clamp(0.0, 1.0);
    let r0 = sanitize_non_neg(radii[i0], fallback_radius);
    let r1 = sanitize_non_neg(radii[i1], fallback_radius);
    r0 + (r1 - r0) * frac
}

fn clamp_quat_angle(q: Quat, max_angle_rad: f32) -> Quat {
    let qn = if q.is_finite() && q.length_squared() > 1e-8 {
        let mut norm = q.normalize();
        if norm.w < 0.0 {
            norm = -norm;
        }
        norm
    } else {
        return Quat::IDENTITY;
    };
    let (axis, angle) = qn.to_axis_angle();
    if !angle.is_finite() || angle <= 1e-6 {
        return Quat::IDENTITY;
    }
    let clamped = angle.min(max_angle_rad.max(0.0));
    if clamped <= 1e-6 || !axis.is_finite() || axis.length_squared() <= 1e-8 {
        Quat::IDENTITY
    } else {
        Quat::from_axis_angle(axis.normalize(), clamped).normalize()
    }
}

type CorridorKnot = (f32, Vec3, Option<Vec3>, f32);

fn build_corridor_knots(waypoints: &[DepthWaypoint], depth_span: f32) -> Vec<CorridorKnot> {
    let mut knots: Vec<CorridorKnot> = Vec::with_capacity(waypoints.len() + 1);
    let mut all_pre_resolved = !waypoints.is_empty();
    for wp in waypoints {
        if !wp.pre_resolved_corridor_local {
            all_pre_resolved = false;
        }
        let d = if wp.depth_m.is_finite() {
            wp.depth_m.max(0.0)
        } else {
            0.0
        };
        let off = sanitize_vec3(Vec3::from_array(wp.offset_local), Vec3::ZERO);
        let pos = if wp.pre_resolved_corridor_local {
            off
        } else {
            Vec3::new(off.x, d + off.y, off.z)
        };
        let tang = wp.tangent_local.and_then(|t| {
            let tv = Vec3::from_array(t);
            (tv.is_finite() && tv.length_squared() > 1e-8).then(|| tv.normalize())
        });
        let smoothing = wp
            .corner_smoothing
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.9))
            .unwrap_or(1.0);
        knots.push((d, pos, tang, smoothing));
    }
    if all_pre_resolved {
        // Pre-resolved waypoints follow anatomical spline order (including >= 60 deg bends where
        // `-y` or lateral curves turn sharply). Keep strictly increasing caller `depth_m`, and
        // advance only non-monotonic/reversing segments by cumulative Euclidean chord length.
        let mut prev_pos = Vec3::ZERO;
        let mut prev_s = 0.0_f32;
        for (idx, k) in knots.iter_mut().enumerate() {
            let s = if idx == 0 || k.0 > prev_s + 1e-5 {
                k.0
            } else {
                prev_s + (k.1 - prev_pos).length().max(1e-4)
            };
            k.0 = s;
            prev_s = s;
            prev_pos = k.1;
        }
    } else {
        knots.sort_by(|a, b| a.0.total_cmp(&b.0));
        for i in 1..knots.len() {
            if knots[i].0 <= knots[i - 1].0 + 1e-5 {
                let seg = (knots[i].1 - knots[i - 1].1).length().max(1e-4);
                knots[i].0 = knots[i - 1].0 + seg;
            }
        }
    }
    if knots[0].0 > 1e-4 {
        knots.insert(0, (0.0, Vec3::ZERO, Some(Vec3::Y), 1.0));
    }
    if knots.len() == 1 {
        let d_end = depth_span.max(knots[0].0 + 0.05);
        let end_dir = knots[0].2.unwrap_or(Vec3::Y);
        let end_pos = knots[0].1 + end_dir * (d_end - knots[0].0);
        knots.push((d_end, end_pos, Some(end_dir), knots[0].3));
    }
    knots
}

fn eval_corridor_knots_at_depth(knots: &[CorridorKnot], target_depth: f32) -> (Vec3, Vec3) {
    let n_knots = knots.len();
    let mut tangents: Vec<Vec3> = Vec::with_capacity(n_knots);
    for i in 0..n_knots {
        if let Some(t) = knots[i].2 {
            tangents.push(t);
        } else if i == 0 {
            tangents.push((knots[1].1 - knots[0].1).try_normalize().unwrap_or(Vec3::Y));
        } else if i + 1 == n_knots {
            tangents.push(
                (knots[i].1 - knots[i - 1].1)
                    .try_normalize()
                    .unwrap_or(Vec3::Y),
            );
        } else {
            tangents.push(
                (knots[i + 1].1 - knots[i - 1].1)
                    .try_normalize()
                    .unwrap_or(Vec3::Y),
            );
        }
    }

    let seg_count = n_knots - 1;
    let d_target = if target_depth.is_finite() {
        target_depth
    } else {
        knots[0].0
    };
    let mut seg_idx = seg_count - 1;
    let mut local_t = 1.0_f32;
    if d_target <= knots[0].0 {
        seg_idx = 0;
        local_t = 0.0;
    } else if d_target < knots[seg_count].0 {
        for i in 0..seg_count {
            let d0 = knots[i].0;
            let d1 = knots[i + 1].0;
            if d_target <= d1 || i + 1 == seg_count {
                seg_idx = i;
                let span = d1 - d0;
                local_t = if span > 1e-6 {
                    ((d_target - d0) / span).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                break;
            }
        }
    }

    let p0 = knots[seg_idx].1;
    let p1 = knots[seg_idx + 1].1;
    let chord = (p1 - p0).length().max(1e-4);
    let m0 = tangents[seg_idx] * (chord * knots[seg_idx].3);
    let m1 = tangents[seg_idx + 1] * (chord * knots[seg_idx + 1].3);
    eval_cubic_hermite(p0, m0, p1, m1, local_t)
}

fn eval_synthetic_curve_bend(curve_bend_deg: [f32; 2], depth_span: f32, u: f32) -> (Vec3, Vec3) {
    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
    // 2-point Cubic Hermite spline synthesized from `curve_bend_deg` and `max_depth_m`.
    let rx = if curve_bend_deg[0].is_finite() {
        curve_bend_deg[0].to_radians()
    } else {
        0.0
    };
    let rz = if curve_bend_deg[1].is_finite() {
        curve_bend_deg[1].to_radians()
    } else {
        0.0
    };
    let total_bend = rx.hypot(rz);
    if !total_bend.is_finite() || total_bend <= 1e-6 {
        return (Vec3::new(0.0, u * depth_span, 0.0), Vec3::Y);
    }

    let axis = Vec3::new(rx / total_bend, 0.0, rz / total_bend);
    let q_end = Quat::from_axis_angle(axis, total_bend);
    let t0 = Vec3::Y;
    let t1 = (q_end * Vec3::Y).normalize_or(Vec3::Y);
    let p0 = Vec3::ZERO;
    let p1 = (t0 + t1).normalize_or(Vec3::Y) * depth_span;
    let m0 = t0 * (depth_span * 1.10);
    let m1 = t1 * (depth_span * 0.90);
    eval_cubic_hermite(p0, m0, p1, m1, u)
}

/// Evaluate corridor-local centerline `(position, unit_tangent)` in scaled meters at physical
/// depth `depth_m >= 0.0` across explicit `waypoints` or synthesized `curve_bend_deg`.
fn eval_corridor_centerline_at_depth(
    waypoints: &[DepthWaypoint],
    curve_bend_deg: [f32; 2],
    max_depth_m: f32,
    depth_m: f32,
    scale: f32,
    include_curve_bend: bool,
) -> (Vec3, Vec3) {
    let d = if depth_m.is_finite() {
        depth_m.max(0.0)
    } else {
        0.0
    };
    if waypoints.is_empty() && !include_curve_bend {
        return (Vec3::new(0.0, d, 0.0), Vec3::Y);
    }
    let unscaled_max = (max_depth_m / scale.max(1e-4)).max(0.05);
    let unscaled_d = (d / scale.max(1e-4)).max(0.0);
    let (sp, st) = sample_corridor_hermite_spline_at_depth(
        waypoints,
        curve_bend_deg,
        unscaled_max,
        unscaled_d,
    );
    let sp_scaled = sp * scale;
    let cx = if sp_scaled.x.is_finite() { sp_scaled.x } else { 0.0 };
    let cy = if sp_scaled.y.is_finite() { sp_scaled.y } else { d };
    let cz = if sp_scaled.z.is_finite() { sp_scaled.z } else { 0.0 };
    let tan = if st.is_finite() && st.length_squared() > 1e-6 {
        st.normalize()
    } else {
        Vec3::Y
    };
    (Vec3::new(cx, cy, cz), tan)
}

fn corridor_safe_rotation_arc(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    let a = from.normalize_or(Vec3::Y);
    let b = to.normalize_or(Vec3::Y);
    let dot = a.dot(b).clamp(-1.0, 1.0);
    if dot > 0.999999 {
        return Quat::IDENTITY;
    }
    if dot < -0.9999 {
        let mut axis = fallback_axis - a * fallback_axis.dot(a);
        if !axis.is_finite() || axis.length_squared() <= 1e-8 {
            let ortho = if a.x.abs() < 0.9 { Vec3::X } else { Vec3::Z };
            axis = a.cross(ortho);
        }
        return Quat::from_axis_angle(axis.normalize_or(Vec3::X), std::f32::consts::PI);
    }
    let q = Quat::from_rotation_arc(a, b);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

/// Depth past the entry plane (meters at `scale = 1.0`) over which engagement-only terms of the
/// [`KinematicsTarget`] (the `min_depth_m` floor and the `.bsdf` wall push) fade in, so the
/// target never steps when the authored tip crosses the plane.
const ENTRY_ENGAGE_FADE_M: f32 = 0.006;

/// Probe-axis angle (degrees off the corridor axis) up to which the coaxial pull keeps its full
/// comfort-margin weight, and the width of the band above it over which the pull fades to zero.
const COAXIAL_PULL_FULL_DEG: f32 = 85.0;
const COAXIAL_PULL_FADE_BAND_DEG: f32 = 20.0;

fn smoothstep01(t: f32) -> f32 {
    let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    t * t * (3.0 - 2.0 * t)
}

/// Coaxial alignment pull weight in `[0, 1]` shared by the engaged and pre-entry
/// [`KinematicsTarget`] branches for a probe axis `angle_deg` off the corridor axis.
///
/// Exact coaxial pull (`1.0`) up to `55°`, then a comfort margin growing C^1 to `16°` across
/// `[55°, 85°]` (weight `(85 - 16) / 85` at `85°`), then a smoothstep fade to zero across
/// `[85°, 105°]`. Continuous everywhere: a probe axis sweeping through `85°` never flips the
/// target orientation in one tick.
fn coaxial_align_pull_weight(angle_deg: f32) -> f32 {
    if !angle_deg.is_finite() {
        return 0.0;
    }
    let margin_deg = 16.0 * smoothstep01((angle_deg - 55.0) / 30.0);
    let excess_pull = if angle_deg <= margin_deg.max(1e-3) {
        1.0
    } else {
        ((angle_deg - margin_deg) / angle_deg).clamp(0.0, 1.0)
    };
    let fade = 1.0 - smoothstep01((angle_deg - COAXIAL_PULL_FULL_DEG) / COAXIAL_PULL_FADE_BAND_DEG);
    (excess_pull * fade).clamp(0.0, 1.0)
}

/// Axial station (meters, `>= 0`) of the [`KinematicsTarget`] for an authored tip depth.
///
/// Identical to `depth_m.clamp(min_depth, max_depth).max(0.0)` once `depth_m >= min_depth`. Below
/// a positive `min_depth` the floor is faded in from the entry plane (value `0`, slope `1` at
/// `depth_m = 0`, matching the pre-entry branch) instead of stepping the target by `min_depth`
/// the moment the tip crosses the plane. The fade span is at least half of `min_depth`, which
/// keeps the target below ~3x the authored axial speed while it catches up.
fn kinematic_target_depth_m(depth_m: f32, min_depth: f32, max_depth: f32, scale: f32) -> f32 {
    let d = depth_m.max(0.0);
    let lifted = if d >= min_depth {
        d
    } else {
        let span = (ENTRY_ENGAGE_FADE_M * scale).max(0.5 * min_depth).max(1e-5);
        d + (min_depth - d) * smoothstep01(d / span)
    };
    lifted.min(max_depth).max(0.0)
}

/// Evaluate corridor-local Cubic Hermite spline `(position, unit_tangent)` at physical depth
/// `depth_m` (meters) across either explicit `waypoints` or a synthesized 2-point Hermite curve
/// from `curve_bend_deg`.
pub fn sample_corridor_hermite_spline_at_depth(
    waypoints: &[DepthWaypoint],
    curve_bend_deg: [f32; 2],
    max_depth_m: f32,
    depth_m: f32,
) -> (Vec3, Vec3) {
    let depth_span = if max_depth_m.is_finite() {
        max_depth_m.max(0.05)
    } else {
        0.05
    };
    if !waypoints.is_empty() {
        let knots = build_corridor_knots(waypoints, depth_span);
        return eval_corridor_knots_at_depth(&knots, depth_m);
    }

    let u = if depth_m.is_finite() {
        (depth_m / depth_span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    eval_synthetic_curve_bend(curve_bend_deg, depth_span, u)
}

/// Evaluate corridor-local Cubic Hermite spline `(position, unit_tangent)` at `u in [0, 1]`
/// across either explicit `waypoints` (parameterized by physical depth) or a synthesized 2-point
/// Hermite curve from `curve_bend_deg`.
pub fn sample_corridor_hermite_spline(
    waypoints: &[DepthWaypoint],
    curve_bend_deg: [f32; 2],
    max_depth_m: f32,
    u: f32,
) -> (Vec3, Vec3) {
    let u = if u.is_finite() { u.clamp(0.0, 1.0) } else { 0.0 };
    let depth_span = if max_depth_m.is_finite() {
        max_depth_m.max(0.05)
    } else {
        0.05
    };

    if !waypoints.is_empty() {
        let knots = build_corridor_knots(waypoints, depth_span);
        let d_min = knots[0].0;
        let d_max = knots[knots.len() - 1].0;
        let target_depth = d_min + u * (d_max - d_min).max(0.0);
        return eval_corridor_knots_at_depth(&knots, target_depth);
    }

    eval_synthetic_curve_bend(curve_bend_deg, depth_span, u)
}

fn interpolate_corridor_radius(
    waypoints: &[DepthWaypoint],
    entry_radius: f32,
    depth_m: f32,
    scale: f32,
) -> f32 {
    let entry_r = entry_radius.max(1e-4);
    if waypoints.is_empty() {
        return entry_r;
    }
    let mut samples: Vec<(f32, f32)> = Vec::with_capacity(waypoints.len() + 1);
    for wp in waypoints {
        if let Some(wr) = wp.radius_m.filter(|v| v.is_finite() && *v > 1e-4) {
            let d = sanitize_non_neg(wp.depth_m, 0.0) * scale;
            let r = (wr * scale).max(1e-4);
            samples.push((d, r));
        }
    }
    if samples.is_empty() {
        return entry_r;
    }
    samples.sort_by(|a, b| a.0.total_cmp(&b.0));
    if samples[0].0 > 1e-4 * scale {
        samples.insert(0, (0.0, entry_r));
    }
    let d = if depth_m.is_finite() { depth_m } else { 0.0 };
    if d <= samples[0].0 {
        return samples[0].1;
    }
    let last = samples[samples.len() - 1];
    if d >= last.0 {
        return last.1;
    }
    for win in samples.windows(2) {
        let (d0, r0) = win[0];
        let (d1, r1) = win[1];
        if d <= d1 {
            let span = d1 - d0;
            if span <= 1e-6 {
                return r0.max(1e-4);
            }
            let t = ((d - d0) / span).clamp(0.0, 1.0);
            return (r0 + (r1 - r0) * t).max(1e-4);
        }
    }
    last.1
}

/// Arbitrate across multiple candidate corridors using approach-hemisphere filtering, probe
/// forward detection cone filtering, aim-angle hysteresis, and proximity + aim-weighted scoring.
pub fn select_best_corridor(
    probe_base_world: TransformPod,
    probe_tip_world: Vec3,
    probe_axis_world: Option<Vec3>,
    candidates: &[CorridorCandidate<'_>],
    current_locked_id: Option<&str>,
    cfg: &CorridorSelectionConfig,
) -> CorridorSelectionResult {
    let probe_base_pos = sanitize_vec3(probe_base_world.position_vec3(), Vec3::ZERO);
    let probe_base_rot = probe_base_world.rotation_quat();
    let probe_tip_pos = sanitize_vec3(probe_tip_world, probe_base_pos);
    let probe_axis = probe_axis_world
        .and_then(|v| {
            if v.is_finite() {
                v.try_normalize().filter(|n| n.is_finite())
            } else {
                None
            }
        })
        .or_else(|| (probe_tip_pos - probe_base_pos).try_normalize())
        .or_else(|| (probe_base_rot * Vec3::Y).try_normalize())
        .unwrap_or(Vec3::Y);

    let detection_angle_deg = if cfg.detection_angle_deg.is_finite() {
        cfg.detection_angle_deg.clamp(0.0, 180.0)
    } else {
        100.0
    };
    let detection_margin_m = sanitize_non_neg(cfg.detection_margin_m, 0.06);
    let aim_weight = sanitize_non_neg(cfg.aim_weight, 2.5);
    let lock_bonus = sanitize_non_neg(cfg.lock_bonus, 0.25);

    let mut best: Option<(String, f32, f32, f32, f32)> = None;

    for cand in candidates {
        let corridor_pos = sanitize_vec3(cand.corridor_world.position_vec3(), Vec3::ZERO);
        let corridor_rot = cand.corridor_world.rotation_quat();
        let corridor_inward = (corridor_rot * Vec3::Y)
            .try_normalize()
            .unwrap_or(Vec3::Y);

        let entry_radius = sanitize_non_neg(cand.corridor.entry_radius_m, 0.04).max(1e-4);
        let max_depth = sanitize_non_neg(cand.corridor.max_depth_m, 0.20);

        let tip_local = corridor_rot.inverse() * (probe_tip_pos - corridor_pos);
        if !tip_local.is_finite() {
            continue;
        }
        let depth_m = tip_local.y;
        let radial_dist = tip_local.x.hypot(tip_local.z);

        let radial_capture = entry_radius * 3.0 + detection_margin_m;
        let min_detect_depth = -radial_capture;
        let max_detect_depth = max_depth + 0.05;
        if depth_m < min_detect_depth || depth_m > max_detect_depth || radial_dist > radial_capture {
            continue;
        }

        // Reject rear-hemisphere approaches relative to corridor outward normal `-corridor_inward`.
        let max_approach_deg = if cand.approach_angle_deg.is_finite() {
            cand.approach_angle_deg.clamp(0.0, 180.0)
        } else {
            100.0
        };
        let approach_angle_deg = if let Some(dir) = (probe_base_pos - corridor_pos).try_normalize()
        {
            dir.dot(-corridor_inward)
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees()
        } else {
            0.0
        };
        if !approach_angle_deg.is_finite() || approach_angle_deg > max_approach_deg {
            continue;
        }

        // Reject candidates outside the probe's forward detection cone.
        let target_pt = corridor_pos + corridor_inward * depth_m.clamp(0.0, max_depth);
        let detect_angle_deg = if let Some(to_target) = (target_pt - probe_base_pos).try_normalize()
        {
            probe_axis
                .dot(to_target)
                .clamp(-1.0, 1.0)
                .acos()
                .to_degrees()
        } else {
            0.0
        };
        if !detect_angle_deg.is_finite() || detect_angle_deg > detection_angle_deg {
            continue;
        }

        // Aim alignment & anti-chatter lock hysteresis.
        let is_locked = current_locked_id.is_some_and(|locked| locked == cand.id);
        let aim_limit_deg = sanitize_non_neg(cand.aim_angle_deg, 18.0).min(180.0);
        let hold_limit_deg = sanitize_non_neg(cand.hold_aim_angle_deg, aim_limit_deg + 10.0)
            .max(aim_limit_deg)
            .min(180.0);
        let active_aim_limit = if is_locked {
            hold_limit_deg
        } else {
            aim_limit_deg
        };

        let aim_cos = probe_axis.dot(corridor_inward).clamp(-1.0, 1.0);
        let aim_angle_deg = aim_cos.acos().to_degrees();
        if !aim_angle_deg.is_finite() || aim_angle_deg > active_aim_limit {
            continue;
        }

        // Normalized proximity in [0, 1] + aim-weighted score + lock stickiness.
        let radial_prox = 1.0 - (radial_dist / radial_capture.max(1e-4)).clamp(0.0, 1.0);
        let axial_prox = if depth_m < 0.0 {
            (1.0 + depth_m / radial_capture.max(1e-4)).clamp(0.0, 1.0)
        } else if depth_m > max_depth {
            (1.0 - (depth_m - max_depth) / 0.05).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let proximity = 0.65 * radial_prox + 0.35 * axial_prox;
        let mut score = proximity + aim_weight * aim_cos.max(0.0);
        if is_locked {
            score += lock_bonus;
        }
        if !score.is_finite() {
            continue;
        }

        let is_better = match &best {
            None => true,
            Some((best_id, best_score, _, _, _)) => {
                score > *best_score + 1e-6
                    || ((score - *best_score).abs() <= 1e-6 && cand.id < best_id.as_str())
            }
        };
        if is_better {
            best = Some((
                cand.id.to_string(),
                score,
                aim_angle_deg,
                approach_angle_deg,
                depth_m,
            ));
        }
    }

    match best {
        Some((id, score, aim_angle_deg, approach_angle_deg, depth_m)) => CorridorSelectionResult {
            selected_id: Some(id),
            score,
            aim_angle_deg,
            approach_angle_deg,
            depth_m,
        },
        None => CorridorSelectionResult::default(),
    }
}

#[allow(clippy::too_many_arguments)]
fn solve_chain_conformance(
    chain: Option<&ChainProbeGeometry>,
    waypoints: &[DepthWaypoint],
    curve_bend_deg: [f32; 2],
    depth_m: f32,
    clamped_depth_m: f32,
    max_depth_m: f32,
    entry_radius_m: f32,
    probe_base_rot: Quat,
    corridor_rot: Quat,
    approach_hemi_rejected: bool,
) -> Vec<BonePoseOverride> {
    let Some(chain) = chain else {
        return Vec::new();
    };
    if chain.chain_bone_ids.is_empty() {
        return Vec::new();
    }

    let n = chain.chain_bone_ids.len();
    if approach_hemi_rejected {
        return chain
            .chain_bone_ids
            .iter()
            .map(|&bone_id| BonePoseOverride {
                bone_id,
                local_translation: None,
                local_rotation: Some(Quat::IDENTITY.to_array()),
                local_scale: None,
                weight: 0.0,
            })
            .collect();
    }

    let base_bend_deg = sanitize_non_neg(chain.max_bend_per_joint_deg, 0.0);
    let bend_range_deg = sanitize_non_neg(chain.bend_cone_range_deg, 0.0);

    if chain.segment_lengths_m.is_empty() {
        let weight = if depth_m >= 0.0 && clamped_depth_m >= 0.0 {
            1.0
        } else {
            let approach_window = entry_radius_m.max(0.05);
            let t = (1.0 + depth_m / approach_window).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };

        let mut overrides = Vec::with_capacity(n);
        let mut prev_tangent = Vec3::Y;
        for (idx, &bone_id) in chain.chain_bone_ids.iter().enumerate() {
            let u = (idx + 1) as f32 / n as f32;
            let frac = if n <= 1 {
                0.0
            } else {
                idx as f32 / (n - 1) as f32
            };
            let joint_max_bend_rad = (base_bend_deg + frac * bend_range_deg).to_radians();
            let (_pos, tangent) =
                sample_corridor_hermite_spline(waypoints, curve_bend_deg, max_depth_m, u);
            let raw_inc = Quat::from_rotation_arc(prev_tangent, tangent);
            let clamped_inc = clamp_quat_angle(raw_inc, joint_max_bend_rad);
            let attenuated_rot = Quat::IDENTITY.slerp(clamped_inc, weight).normalize();
            prev_tangent = tangent;

            overrides.push(BonePoseOverride {
                bone_id,
                local_translation: None,
                local_rotation: Some(attenuated_rot.to_array()),
                local_scale: None,
                weight,
            });
        }
        return overrides;
    }

    // Progressive depth-aware conformance: distal tip sits at `tip_depth_m`, while each proximal
    // joint sits `dist_from_tip` behind it and only starts conforming once `seg_depth > -entry_radius_m`.
    let fallback_seg_len = (max_depth_m / n as f32).max(0.02);
    let seg_lens: Vec<f32> = (0..n)
        .map(|i| {
            let raw = chain
                .segment_lengths_m
                .get(i)
                .or_else(|| chain.segment_lengths_m.last())
                .copied()
                .unwrap_or(fallback_seg_len);
            if raw.is_finite() && raw > 1e-4 {
                raw
            } else {
                fallback_seg_len
            }
        })
        .collect();
    let total_chain_len: f32 = seg_lens.iter().sum();
    if !total_chain_len.is_finite() || total_chain_len <= 1e-6 {
        return Vec::new();
    }

    let tip_depth_m = if depth_m < 0.0 {
        depth_m
    } else {
        clamped_depth_m
    };
    let approach_window = entry_radius_m.max(1e-4);

    // Track probe orientation frame in corridor-local space so joint 0 smoothly aligns from
    // `(corridor_rot.inverse() * (probe_base_rot * Vec3::Y))` into the corridor tangent regardless
    // of arbitrary 3D probe twist/roll.
    let mut cur_frame = (corridor_rot.inverse() * probe_base_rot).normalize();
    if !cur_frame.is_finite() || cur_frame.length_squared() <= 1e-8 {
        cur_frame = Quat::IDENTITY;
    }

    let mut overrides = Vec::with_capacity(n);
    for (idx, &bone_id) in chain.chain_bone_ids.iter().enumerate() {
        let dist_from_tip: f32 = seg_lens[(idx + 1)..n].iter().sum();
        let seg_depth = tip_depth_m - dist_from_tip;
        let seg_weight = if seg_depth >= 0.0 {
            1.0
        } else if seg_depth > -approach_window {
            let t = (1.0 + seg_depth / approach_window).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        } else {
            0.0
        };

        if seg_weight <= 1e-6 {
            overrides.push(BonePoseOverride {
                bone_id,
                local_translation: None,
                local_rotation: Some(Quat::IDENTITY.to_array()),
                local_scale: None,
                weight: 0.0,
            });
            continue;
        }

        let cur_tangent = (cur_frame * Vec3::Y).try_normalize().unwrap_or(Vec3::Y);
        let (_pos, target_tangent) = sample_corridor_hermite_spline_at_depth(
            waypoints,
            curve_bend_deg,
            max_depth_m,
            seg_depth.max(0.0),
        );
        let frac = if n <= 1 {
            0.0
        } else {
            idx as f32 / (n - 1) as f32
        };
        let joint_max_bend_rad = (base_bend_deg + frac * bend_range_deg).to_radians();
        let raw_inc_corridor = Quat::from_rotation_arc(cur_tangent, target_tangent);
        let clamped_corridor = clamp_quat_angle(raw_inc_corridor, joint_max_bend_rad);
        let attenuated_corridor = Quat::IDENTITY.slerp(clamped_corridor, seg_weight).normalize();
        let local_rot_raw = (cur_frame.inverse() * attenuated_corridor * cur_frame).normalize();
        let local_rot = if local_rot_raw.is_finite() {
            local_rot_raw
        } else {
            Quat::IDENTITY
        };
        cur_frame = (attenuated_corridor * cur_frame).normalize();

        overrides.push(BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: Some(local_rot.to_array()),
            local_scale: None,
            weight: seg_weight,
        });
    }
    overrides
}

/// Solve 5-DoF constrained corridor contact and optional multi-bone Cubic Hermite chain conformance
/// with `parent_scale = 1.0`.
pub fn solve_corridor_contact(input: &CorridorSolveInput) -> CorridorSolveOutput {
    solve_corridor_contact_scaled(input, 1.0)
}

/// Solve 5-DoF constrained corridor contact and optional multi-bone Cubic Hermite chain conformance,
/// scaling `entry_radius_m`, `min_depth_m`, and `max_depth_m` by `parent_scale.clamp(0.25, 4.0)`.
pub fn solve_corridor_contact_scaled(
    input: &CorridorSolveInput,
    parent_scale: f32,
) -> CorridorSolveOutput {
    let opts = CorridorExtendedOptions {
        parent_scale,
        ..Default::default()
    };
    solve_corridor_contact_extended(input, &opts, None).base
}

/// Full corridor contact solver supporting bone-anchored `[[depth_waypoints]]` Cubic Hermite
/// splines, angular hysteresis cone locking (`aim_angle_deg < hold_aim_angle_deg`),
/// hand-grip conforming (`stroke_drag`, `stroke_follow_through`), and 3-knob biomechanical defaults.
pub fn solve_corridor_contact_extended(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    state: Option<&mut CorridorHysteresisState>,
) -> CorridorExtendedOutput {
    solve_corridor_contact_with_funnel(input, opts, None, state)
}

/// Full corridor contact solver with optional anisotropic elliptical pre-entry funnel,
/// unilateral keep-out clearance hyperplane, and viscoelastic entry-yield threshold
/// ([`CorridorFunnelConfig`]).
///
/// When `funnel` is `None` or [`CorridorFunnelConfig::is_legacy_isotropic`], produces bit-exact
/// legacy circular corridor behavior so 100% of existing packs and tests remain unchanged.
pub fn solve_corridor_contact_with_funnel(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    funnel: Option<&CorridorFunnelConfig>,
    state: Option<&mut CorridorHysteresisState>,
) -> CorridorExtendedOutput {
    solve_corridor_contact_inner(input, opts, None, funnel, state, true).0
}

/// Full corridor contact solver with optional tapered probe cross-section (`TaperedProbeSpec`),
/// automatic axial shoulder-stop clamping at `max_safe_dilation_m`, and entry-rim radius tracking.
pub fn solve_corridor_contact_tapered(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    taper: Option<&TaperedProbeSpec<'_>>,
    funnel: Option<&CorridorFunnelConfig>,
    hyst: Option<&mut CorridorHysteresisState>,
) -> TaperedCorridorOutput {
    solve_tapered(input, opts, taper, funnel, hyst, true)
}

/// The measured pass needs contact, rim radius and approach weight. An SDF samples
/// the kinematic centerline for strain, so retain the target in that case.
pub(crate) fn observe_corridor_contact_tapered(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    taper: Option<&TaperedProbeSpec<'_>>,
    funnel: Option<&CorridorFunnelConfig>,
    hyst: Option<&mut CorridorHysteresisState>,
) -> (CorridorContactTelemetry, f32, f32) {
    let out = solve_tapered(input, opts, taper, funnel, hyst, opts.corridor_sdf.is_some());
    (out.base.base.telemetry, out.rim_radius_at_entry_m, out.base.approach_weight)
}

fn solve_tapered(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    taper: Option<&TaperedProbeSpec<'_>>,
    funnel: Option<&CorridorFunnelConfig>,
    hyst: Option<&mut CorridorHysteresisState>,
    build_target: bool,
) -> TaperedCorridorOutput {
    let active_taper = taper.filter(|t| !t.segment_radii_tip_to_base_m.is_empty());
    let raw_scale = if opts.parent_scale.is_finite() && opts.parent_scale > 0.0 {
        opts.parent_scale
    } else {
        1.0
    };
    let scale = raw_scale.clamp(0.25, 4.0);

    let mut effective_input = input.clone();
    let mut stop_depth: Option<f32> = None;
    let raw_min_depth = if input.corridor.min_depth_m.is_finite() {
        input.corridor.min_depth_m * scale
    } else {
        0.0
    };
    let raw_max_depth = if input.corridor.max_depth_m.is_finite() {
        (input.corridor.max_depth_m * scale).max(raw_min_depth)
    } else {
        raw_min_depth
    };

    if let Some(t) = active_taper {
        let entry_r_scaled = if input.corridor.entry_radius_m.is_finite() {
            (input.corridor.entry_radius_m * scale).max(1e-4)
        } else {
            1e-4 * scale
        };
        let max_safe = t
            .max_safe_dilation_m
            .filter(|v| v.is_finite())
            .unwrap_or(entry_r_scaled * 1.45);
        stop_depth = compute_tapered_shoulder_stop_depth(
            t.segment_radii_tip_to_base_m,
            t.probe_length_m,
            max_safe,
        );
        if let Some(sd) = stop_depth {
            let clamped_unscaled = (raw_max_depth.min(sd).max(0.0)) / scale;
            effective_input.corridor.max_depth_m = clamped_unscaled;
            if effective_input.corridor.min_depth_m.is_finite() {
                effective_input.corridor.min_depth_m =
                    effective_input.corridor.min_depth_m.min(clamped_unscaled);
            }
        }
    }

    let (base, effective_max_depth_m) =
        solve_corridor_contact_inner(&effective_input, opts, active_taper, funnel, hyst, build_target);

    let rim_radius_at_entry_m = if let Some(t) = active_taper {
        let station = base.base.telemetry.depth_m.clamp(0.0, effective_max_depth_m);
        sample_tapered_probe_radius_at_station(
            t.segment_radii_tip_to_base_m,
            t.probe_length_m,
            station,
        )
        .unwrap_or_else(|| sanitize_non_neg(input.probe_radius_m, 0.0))
    } else {
        sanitize_non_neg(input.probe_radius_m, 0.0)
    };

    let shoulder_limited = stop_depth.is_some_and(|sd| sd <= raw_max_depth + 1e-5);
    let shoulder_stop_engaged =
        shoulder_limited && base.base.telemetry.depth_m >= effective_max_depth_m - 0.002;

    TaperedCorridorOutput {
        base,
        rim_radius_at_entry_m,
        shoulder_stop_engaged,
        effective_max_depth_m,
    }
}

fn solve_corridor_contact_inner(
    input: &CorridorSolveInput,
    opts: &CorridorExtendedOptions<'_>,
    taper: Option<&TaperedProbeSpec<'_>>,
    funnel: Option<&CorridorFunnelConfig>,
    mut state: Option<&mut CorridorHysteresisState>,
    build_target: bool,
) -> (CorridorExtendedOutput, f32) {
    let active_funnel = funnel.filter(|f| !f.is_legacy_isotropic());
    let raw_scale = if opts.parent_scale.is_finite() && opts.parent_scale > 0.0 {
        opts.parent_scale
    } else {
        1.0
    };
    let scale = raw_scale.clamp(0.25, 4.0);
    let derived = opts.biomechanics.map(CorridorBiomechanics::to_derived_tuning);

    let corridor_pos = sanitize_vec3(input.corridor_world.position_vec3(), Vec3::ZERO);
    let corridor_rot = input.corridor_world.rotation_quat();
    let probe_base_pos = sanitize_vec3(input.probe_base_world.position_vec3(), corridor_pos);
    let probe_base_rot = input.probe_base_world.rotation_quat();
    let probe_tip_pos = sanitize_vec3(input.probe_tip_world, probe_base_pos);

    // 1. Frame Projection into corridor local space (origin = entry, +Y = inward, X/Z = radial).
    let inv_corridor_rot = corridor_rot.inverse();
    let tip_local = inv_corridor_rot * (probe_tip_pos - corridor_pos);

    let raw_dx = if tip_local.x.is_finite() { tip_local.x } else { 0.0 };
    let raw_dz = if tip_local.z.is_finite() { tip_local.z } else { 0.0 };
    let depth_m = if tip_local.y.is_finite() { tip_local.y } else { 0.0 };

    let min_depth = if input.corridor.min_depth_m.is_finite() {
        input.corridor.min_depth_m * scale
    } else {
        0.0
    };
    let max_depth = if input.corridor.max_depth_m.is_finite() {
        (input.corridor.max_depth_m * scale).max(min_depth)
    } else {
        min_depth
    };
    let clamped_depth_m = depth_m.clamp(min_depth, max_depth);

    // 1b. Spline-following centerline & local tangent when explicit `depth_waypoints` are authored.
    //     At `depth_m <= 0.0` (pre-entry) or without waypoints, centerline is `(0, 0)` and tangent is `+Y`.
    let (spline_center_xz, spline_tangent_local) = if !opts.waypoints.is_empty() && depth_m > 0.0 {
        let (sp_scaled, tan) = eval_corridor_centerline_at_depth(
            opts.waypoints,
            input.corridor.curve_bend_deg,
            max_depth,
            clamped_depth_m.max(0.0),
            scale,
            false,
        );
        ([sp_scaled.x, sp_scaled.z], tan)
    } else {
        ([0.0, 0.0], Vec3::Y)
    };
    let dx = raw_dx - spline_center_xz[0];
    let dz = raw_dz - spline_center_xz[1];

    // 2. Lateral Centering (2 DoF) & 4. Bounded Axial Slide (1 DoF) with smooth approach attenuation.
    let radial_corr_local = -Vec3::new(dx, 0.0, dz);
    let entry_radius = if input.corridor.entry_radius_m.is_finite() {
        (input.corridor.entry_radius_m * scale).max(1e-4)
    } else {
        1e-4
    };
    let (entry_rx, entry_rz) = active_funnel.map_or((entry_radius, entry_radius), |f| {
        f.resolved_radii_m(entry_radius, scale)
    });
    let entry_r_mean = (entry_rx * entry_rz).sqrt().max(1e-4);
    let probe_radius = sanitize_non_neg(input.probe_radius_m, 0.0);
    // Approach-funnel clearance: when approaching in front of a non-negative entry plane
    // (`depth_m < 0.0 && min_depth >= 0.0`), center radially and align cone without sucking the
    // probe axially forward into the face/lips before the animation advances into the entry plane.
    let axial_corr_local = if depth_m < 0.0 && min_depth >= 0.0 {
        Vec3::ZERO
    } else {
        Vec3::new(0.0, clamped_depth_m - depth_m, 0.0)
    };

    let effective_hyst_cfg = opts.cone_hysteresis.or_else(|| {
        derived.map(|d| CorridorConeHysteresisConfig {
            aim_angle_deg: d.aim_angle_deg,
            hold_aim_angle_deg: d.hold_aim_angle_deg,
            approach_angle_deg: Some(120.0),
        })
    });

    let corridor_inward_world = corridor_rot * Vec3::Y;
    let _ = spline_tangent_local;
    let explicit_probe_axis = opts.probe_axis_world.and_then(|v| {
        if v.is_finite() {
            v.try_normalize().filter(|n| n.is_finite())
        } else {
            None
        }
    });
    let probe_axis_world = explicit_probe_axis
        .or_else(|| (probe_tip_pos - probe_base_pos).try_normalize())
        .unwrap_or(corridor_inward_world);

    // Optional approach-hemisphere guard rejecting rear-hemisphere captures where `probe_base_pos`
    // lies behind the corridor entry plane relative to `-corridor_inward_world`.
    // Once locked, apply a smooth 15 deg hysteresis fade band so grazing the boundary never snaps.
    let was_locked_prior = state.as_deref().is_some_and(|s| s.cone_locked);
    let (approach_hemi_rejected, hemi_weight) = effective_hyst_cfg
        .and_then(|c| c.approach_angle_deg)
        .filter(|deg| deg.is_finite())
        .map_or((false, 1.0_f32), |max_approach_deg| {
            let limit = max_approach_deg.clamp(0.0, 180.0);
            let hold_limit = if was_locked_prior {
                (limit + 15.0).min(165.0)
            } else {
                limit
            };
            if let Some(dir) = (probe_base_pos - corridor_pos).try_normalize() {
                let angle_deg = dir
                    .dot(-corridor_inward_world)
                    .clamp(-1.0, 1.0)
                    .acos()
                    .to_degrees();
                if !angle_deg.is_finite() || angle_deg <= limit {
                    (false, 1.0)
                } else if was_locked_prior && angle_deg < hold_limit {
                    let t = ((hold_limit - angle_deg) / (hold_limit - limit).max(1e-3))
                        .clamp(0.0, 1.0);
                    (false, t * t * (3.0 - 2.0 * t))
                } else {
                    (true, 0.0)
                }
            } else {
                (false, 1.0)
            }
        });

    // Smoothstep approach attenuation over `[-entry_capture_m, 0.0]` so distant actors are never
    // snapped or teleported together when `depth_m < 0.0`.
    let custom_funnel_depth_m = active_funnel
        .filter(|f| f.funnel_depth_m.is_finite() && f.funnel_depth_m > 1e-5)
        .map(|f| f.resolved_funnel_depth_m(scale));
    let entry_capture_m = custom_funnel_depth_m
        .unwrap_or_else(|| (entry_rx.max(entry_rz) * 3.0).max(0.15 * scale));
    let base_approach_weight = if depth_m >= 0.0 {
        1.0
    } else {
        let t = (1.0 + depth_m / entry_capture_m).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // Optional explicit radial capture radius hysteresis (`radial_capture_radius_m > 0`).
    // Unset (`<= 0`) preserves unconstrained legacy radial centering.
    let radial_dist_pre = dx.hypot(dz);
    let prev_capture_state = state
        .as_deref()
        .map_or(CorridorCaptureState::Missed, |s| s.capture_state);
    let radial_capture_rejected = active_funnel
        .filter(|f| f.radial_capture_radius_m.is_finite() && f.radial_capture_radius_m > 1e-4)
        .is_some_and(|f| {
            let r_cap = f.radial_capture_radius_m * scale;
            let limit = if prev_capture_state == CorridorCaptureState::Engaged {
                r_cap * 1.35
            } else {
                r_cap
            };
            radial_dist_pre > limit
        });
    let approach_weight = if radial_capture_rejected {
        0.0
    } else {
        (base_approach_weight * hemi_weight).clamp(0.0, 1.0)
    };

    // 3. Angular Cone Alignment (2 DoF) with optional angular hysteresis (`aim_angle_deg < hold_aim_angle_deg`).
    let current_angle_deg = probe_axis_world
        .dot(corridor_inward_world)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees();

    let (cone_locked, effective_cone_limit_deg) = if let Some(hyst_cfg) = effective_hyst_cfg {
        let aim_deg = sanitize_non_neg(hyst_cfg.aim_angle_deg, 18.0).min(85.0);
        let hold_deg = sanitize_non_neg(hyst_cfg.hold_aim_angle_deg, aim_deg + 10.0)
            .max(aim_deg + 1.0)
            .min(89.0);
        let was_locked = state.as_deref().is_some_and(|s| s.cone_locked);
        let in_capture =
            !approach_hemi_rejected && depth_m >= -entry_capture_m && depth_m <= max_depth + 0.05;
        let now_locked = if !in_capture {
            false
        } else if was_locked {
            current_angle_deg <= hold_deg
        } else {
            current_angle_deg <= aim_deg
        };
        if let Some(st) = state.as_deref_mut() {
            st.cone_locked = now_locked;
            let target_blend = if now_locked { 1.0 } else { 0.0 };
            if input.dt.is_finite() && input.dt > 1e-6 {
                let alpha = 1.0 - (-input.dt / 0.18).exp();
                st.cone_blend =
                    (st.cone_blend + (target_blend - st.cone_blend) * alpha).clamp(0.0, 1.0);
            } else {
                st.cone_blend = target_blend;
            }
        }
        let safe_max_cone_deg = sanitize_non_neg(input.corridor.max_cone_deg, 0.0);
        let eff_limit = if now_locked {
            safe_max_cone_deg.min(hold_deg)
        } else {
            safe_max_cone_deg
        };
        (now_locked, eff_limit)
    } else {
        (
            !approach_hemi_rejected && depth_m >= 0.0,
            sanitize_non_neg(input.corridor.max_cone_deg, 0.0),
        )
    };

    let cone_weight = if effective_hyst_cfg.is_some() {
        let lock_factor = state
            .as_deref()
            .map_or(if cone_locked { 1.0 } else { 0.0 }, |st| st.cone_blend);
        approach_weight * lock_factor
    } else {
        approach_weight
    };

    let (mut probe_target_rot_world, corridor_target_rot_world) = solve_cone_alignment(
        probe_axis_world,
        corridor_inward_world,
        probe_base_rot,
        corridor_rot,
        effective_cone_limit_deg,
        input.probe_yield,
        input.corridor_yield,
        cone_weight,
    );

    // Active interior coaxial alignment: beyond hard outer cone clamping, when stateful
    // hysteresis tracking is enabled and the probe enters the near-cavity guide window
    // (`depth_m > -0.03 * scale`), smoothly align `probe_target_rot_world` toward
    // `corridor_inward_world` outside a gentle `5°` comfort deadzone so tilted props align coaxially.
    if effective_hyst_cfg.is_some() && state.is_some() && cone_weight > 1e-4 && depth_m > -0.03 * scale
    {
        let rot_applied = probe_target_rot_world * probe_base_rot.inverse();
        let current_probe_axis = (rot_applied * probe_axis_world).normalize_or(probe_axis_world);
        let rem_rad = current_probe_axis
            .dot(corridor_inward_world)
            .clamp(-1.0, 1.0)
            .acos();
        let deadzone_rad = 5.0_f32.to_radians();
        if rem_rad.is_finite() && rem_rad > deadzone_rad {
            let cross = current_probe_axis.cross(corridor_inward_world);
            if cross.length_squared() > 1e-8 {
                let guide_u = ((depth_m + 0.03 * scale) / (0.045 * scale)).clamp(0.0, 1.0);
                let guide_s = guide_u * guide_u * (3.0 - 2.0 * guide_u);
                let guide_gain = (0.85 * guide_s * cone_weight).clamp(0.0, 1.0);
                let (wa, _) = normalize_yield_weights(input.probe_yield, input.corridor_yield);
                let steer_rad = (rem_rad - deadzone_rad) * guide_gain * wa;
                if steer_rad > 1e-5 {
                    let q_steer = Quat::from_axis_angle(cross.normalize(), steer_rad);
                    probe_target_rot_world = (q_steer * probe_target_rot_world).normalize();
                }
            }
        }
    }

    // 5. Multi-Bone Cubic Hermite Spline Chain Conformance.
    let chain_bone_overrides = solve_chain_conformance(
        input.chain.as_ref(),
        opts.waypoints,
        input.corridor.curve_bend_deg,
        depth_m,
        clamped_depth_m,
        max_depth,
        entry_radius,
        probe_base_rot,
        corridor_rot,
        approach_hemi_rejected,
    );

    // 6. Telemetry, motion smoothing, hysteretic sliding foley, & peak-depth impact detection.
    let dt_valid = input.dt.is_finite() && input.dt > 1e-6;
    let dt = if dt_valid { input.dt } else { 1.0 / 60.0 };
    let axial_velocity_mps = match input.prev_depth_m {
        Some(prev) if prev.is_finite() && dt_valid => (depth_m - prev) / input.dt,
        _ => 0.0,
    };
    let normalized_depth = (clamped_depth_m / max_depth.max(1e-4)).clamp(0.0, 1.0);
    let radial_dist = dx.hypot(dz);
    let ell_entry_norm = eval_elliptical_radial_norm(dx, dz, entry_rx, entry_rz);
    let within_entry_cross_section = if active_funnel.is_some() {
        ell_entry_norm <= 1.5
    } else {
        radial_dist <= entry_radius * 1.5
    };

    // Smooth entry-yield threshold gating surface brush deflection vs. cavity opening.
    let entry_yield_threshold = active_funnel
        .map_or(0.0, |f| sanitize_non_neg(f.entry_yield_threshold, 0.0).clamp(0.0, 1.0));
    let yield_ref_depth_m = (0.030 * scale).min((max_depth * 0.35).max(0.010 * scale)).max(1e-4);
    let entry_push_norm = if depth_m <= 0.0 {
        0.0
    } else {
        let depth_push = (depth_m / yield_ref_depth_m).clamp(0.0, 1.5);
        let align_factor = (1.0 - (ell_entry_norm - 1.0).max(0.0)).clamp(0.0, 1.0);
        depth_push * align_factor
    };
    let yield_gate = eval_entry_yield_gate(entry_push_norm, entry_yield_threshold);

    let entry_contact = !approach_hemi_rejected
        && !radial_capture_rejected
        && depth_m >= 0.0
        && depth_m <= max_depth + 0.02
        && within_entry_cross_section
        && (entry_yield_threshold <= 1e-5 || yield_gate >= 0.5);

    let capture_state = if entry_contact {
        CorridorCaptureState::Engaged
    } else if approach_weight > 1e-4 && !radial_capture_rejected && !approach_hemi_rejected {
        CorridorCaptureState::Approaching
    } else if prev_capture_state == CorridorCaptureState::Engaged {
        CorridorCaptureState::Disengaged
    } else {
        CorridorCaptureState::Missed
    };
    if let Some(st) = state.as_deref_mut() {
        st.capture_state = capture_state;
    }

    // Continuous piecewise-linear waypoint corridor radius interpolation for accurate radial_strain.
    let effective_corridor_radius =
        interpolate_corridor_radius(opts.waypoints, entry_r_mean, clamped_depth_m.max(0.0), scale);

    let radius_depth_u = if depth_m < 0.0 { 0.0 } else { normalized_depth };
    let effective_probe_radius_m = if opts.probe_segment_radii_m.is_empty() {
        if let Some(t) = taper.filter(|t| !t.segment_radii_tip_to_base_m.is_empty()) {
            let station = depth_m.clamp(0.0, max_depth);
            sample_tapered_probe_radius_at_station(
                t.segment_radii_tip_to_base_m,
                t.probe_length_m,
                station,
            )
            .unwrap_or_else(|| {
                interpolate_probe_radius(
                    opts.probe_segment_radii_m,
                    input.chain.as_ref(),
                    radius_depth_u,
                    probe_radius,
                )
            })
        } else {
            interpolate_probe_radius(
                opts.probe_segment_radii_m,
                input.chain.as_ref(),
                radius_depth_u,
                probe_radius,
            )
        }
    } else {
        interpolate_probe_radius(
            opts.probe_segment_radii_m,
            input.chain.as_ref(),
            radius_depth_u,
            probe_radius,
        )
    };
    // Station and probe radius of the kinematic target itself. They equal the telemetry values
    // above except while a positive `min_depth` floor is still fading in: there the telemetry
    // station jumps from the tip (`u = 0`) to `min_depth` at the entry plane, which would step the
    // radial play of the target, so the radius is taken at the target's own (faded) station.
    let kin_depth_m = kinematic_target_depth_m(depth_m, min_depth, max_depth, scale);
    let taper_radius_active = opts.probe_segment_radii_m.is_empty()
        && taper.is_some_and(|t| !t.segment_radii_tip_to_base_m.is_empty());
    let kin_probe_radius_m = if depth_m < 0.0 || depth_m >= min_depth || taper_radius_active {
        effective_probe_radius_m
    } else {
        interpolate_probe_radius(
            opts.probe_segment_radii_m,
            input.chain.as_ref(),
            (kin_depth_m / max_depth.max(1e-4)).clamp(0.0, 1.0),
            probe_radius,
        )
    };
    // Bounded radial play of the kinematic target about the centerline, shared by the pre-entry
    // and engaged branches so both produce the same position at the entry plane.
    let kin_play_max_m = if kin_probe_radius_m >= effective_corridor_radius * 0.85 {
        0.0
    } else {
        (effective_corridor_radius - kin_probe_radius_m).max(0.0) * 0.5
    };
    let radial_strain = if entry_contact {
        (effective_probe_radius_m / effective_corridor_radius) * yield_gate
    } else {
        0.0
    };
    let anticipated_radial_strain =
        (effective_probe_radius_m / effective_corridor_radius) * approach_weight;

    const VEL_TAU_SEC: f32 = 0.045;
    const SLIDE_START_SPEED_MPS: f32 = 0.06;
    const SLIDE_STOP_SPEED_MPS: f32 = 0.025;
    const SLIDE_STOP_GRACE_SEC: f32 = 0.12;
    const IMPACT_COOLDOWN_SEC: f32 = 0.15;
    const IMPACT_MIN_VEL_MPS: f32 = 0.14;

    let raw_vel = if axial_velocity_mps.is_finite() {
        axial_velocity_mps
    } else {
        0.0
    };
    let min_impact_depth = (0.02 * scale).min(max_depth * 0.45);

    let (smoothed_axial_vel_mps, is_sliding, impact_impulse) =
        if let Some(st) = state.as_deref_mut() {
            if dt_valid {
                let alpha = (1.0 - (-dt / VEL_TAU_SEC).exp()).clamp(0.0, 1.0);
                st.smoothed_axial_vel_mps += (raw_vel - st.smoothed_axial_vel_mps) * alpha;
            } else {
                st.smoothed_axial_vel_mps = raw_vel;
            }
            if !st.smoothed_axial_vel_mps.is_finite() {
                st.smoothed_axial_vel_mps = 0.0;
            }
            let smooth_v = st.smoothed_axial_vel_mps;

            if !entry_contact {
                st.is_sliding = false;
                st.slide_stop_grace_sec = 0.0;
            } else {
                let abs_v = smooth_v.abs();
                if !st.is_sliding {
                    if abs_v >= SLIDE_START_SPEED_MPS {
                        st.is_sliding = true;
                        st.slide_stop_grace_sec = 0.0;
                    }
                } else if abs_v <= SLIDE_STOP_SPEED_MPS {
                    if dt_valid {
                        st.slide_stop_grace_sec += dt;
                    }
                    if st.slide_stop_grace_sec >= SLIDE_STOP_GRACE_SEC {
                        st.is_sliding = false;
                        st.slide_stop_grace_sec = 0.0;
                    }
                } else {
                    st.slide_stop_grace_sec = 0.0;
                }
            }

            if dt_valid && st.impact_cooldown_sec > 0.0 {
                st.impact_cooldown_sec = (st.impact_cooldown_sec - dt).max(0.0);
            }
            let mut impulse = 0.0_f32;
            if !entry_contact {
                st.stroke_was_inward = false;
                st.peak_inward_vel_mps = 0.0;
            } else {
                if raw_vel > 0.02 {
                    st.stroke_was_inward = true;
                    st.peak_inward_vel_mps = st.peak_inward_vel_mps.max(raw_vel);
                }
                let hit_bottom = st.stroke_was_inward && depth_m >= max_depth - 0.005 * scale;
                let reversed_at_peak = st.stroke_was_inward && raw_vel <= 0.0;
                if hit_bottom || reversed_at_peak {
                    if depth_m >= min_impact_depth
                        && st.peak_inward_vel_mps >= IMPACT_MIN_VEL_MPS
                        && st.impact_cooldown_sec <= 0.0
                    {
                        let vel_norm = (st.peak_inward_vel_mps / 1.2).clamp(0.0, 1.0);
                        let depth_norm = (0.35 + 0.65 * normalized_depth).clamp(0.0, 1.0);
                        impulse = (vel_norm * depth_norm).clamp(0.0, 1.0);
                        st.impact_cooldown_sec = IMPACT_COOLDOWN_SEC;
                    }
                    st.stroke_was_inward = false;
                    st.peak_inward_vel_mps = 0.0;
                }
            }

            (smooth_v, st.is_sliding, impulse)
        } else {
            (
                raw_vel,
                entry_contact && raw_vel.abs() >= SLIDE_START_SPEED_MPS,
                0.0,
            )
        };

    // 6b. Pre-entry quadratic capture funnel (`d in [-funnel_depth, 0.0]`), anisotropic elliptical
    //     centering + XPBD compliance radial centering, unilateral keep-out hyperplane deflection,
    //     smooth entry-yield brush resistance, and coupled axial velocity/friction damping.
    let mut local_corr = if let Some(bio_raw) = opts.biomechanics {
        let bio = bio_raw.sanitized();
        let xpbd_k = compute_xpbd_radial_stiffness(bio.firmness, dt);
        let cavity_u = ((depth_m + 0.030 * scale) / (0.030 * scale)).clamp(0.0, 1.0);
        let cavity_s = cavity_u * cavity_u * (3.0 - 2.0 * cavity_u);
        let radial_corr_applied = if let Some(fcfg) = active_funnel {
            let f_depth = fcfg.resolved_funnel_depth_m(scale);
            let f_flare = fcfg.resolved_flare_ratio();
            let funnel_w = eval_pre_entry_funnel_weight_with_depth(depth_m, f_depth);
            let (rx_f, rz_f) =
                eval_elliptical_funnel_radii(entry_rx, entry_rz, depth_m, f_depth, f_flare);
            let ell_f = eval_elliptical_radial_norm(dx, dz, rx_f, rz_f);
            let wall_u = (ell_f - 1.0).clamp(0.0, 1.0);
            let wall_smooth = wall_u * wall_u * (3.0 - 2.0 * wall_u);
            let blend_edge = wall_smooth.max(cavity_s);
            let ax_gain_x = (entry_r_mean / entry_rx).clamp(0.5, 1.8);
            let ax_gain_z = (entry_r_mean / entry_rz).clamp(0.5, 1.8);
            let eff_kx =
                ((xpbd_k * ax_gain_x).clamp(0.05, 1.0) + (1.0 - xpbd_k) * blend_edge).clamp(0.05, 1.0);
            let eff_kz =
                ((xpbd_k * ax_gain_z).clamp(0.05, 1.0) + (1.0 - xpbd_k) * blend_edge).clamp(0.05, 1.0);
            let w_common = if radial_capture_rejected {
                0.0
            } else {
                funnel_w * hemi_weight
            };
            Vec3::new(
                radial_corr_local.x * w_common * eff_kx,
                0.0,
                radial_corr_local.z * w_common * eff_kz,
            )
        } else {
            let funnel_w = eval_pre_entry_funnel_weight(depth_m, scale);
            let funnel_r = eval_pre_entry_funnel_radius(entry_radius, depth_m, scale);
            let wall_u = ((radial_dist - funnel_r) / entry_radius.max(1e-4)).clamp(0.0, 1.0);
            let wall_smooth = wall_u * wall_u * (3.0 - 2.0 * wall_u);
            let effective_radial_k = (xpbd_k + (1.0 - xpbd_k) * wall_smooth.max(cavity_s)).clamp(0.05, 1.0);
            radial_corr_local * (funnel_w * hemi_weight * effective_radial_k)
        };

        let depth_fade_u = (depth_m / (0.015 * scale).max(1e-4)).clamp(0.0, 1.0);
        let depth_fade = depth_fade_u * depth_fade_u * (3.0 - 2.0 * depth_fade_u);
        let radial_fade_u = if active_funnel.is_some() {
            ((ell_entry_norm - 1.0) / 0.5).clamp(0.0, 1.0)
        } else {
            ((radial_dist - entry_radius) / (0.5 * entry_radius).max(1e-4)).clamp(0.0, 1.0)
        };
        let radial_fade = 1.0 - radial_fade_u * radial_fade_u * (3.0 - 2.0 * radial_fade_u);
        let strain_ratio = (effective_probe_radius_m / effective_corridor_radius).clamp(0.0, 1.5);
        let strain_coupling = (0.35 + 0.65 * strain_ratio).clamp(0.0, 1.5);
        let damp_gain = (bio.friction * strain_coupling * 0.22).clamp(0.0, 0.40);
        let max_damp_m = 0.015 * scale;
        let mut axial_damp_m =
            (-smoothed_axial_vel_mps * dt * damp_gain * depth_fade * radial_fade * hemi_weight)
                .clamp(-max_damp_m, max_damp_m);
        if !axial_damp_m.is_finite() {
            axial_damp_m = 0.0;
        }
        let base_axial_y = axial_corr_local.y * approach_weight;
        let mut total_axial_y = base_axial_y + axial_damp_m;
        if depth_m >= min_depth && depth_m <= max_depth {
            let damped_depth = (depth_m + total_axial_y).clamp(min_depth, max_depth);
            total_axial_y = damped_depth - depth_m;
        }
        radial_corr_applied + Vec3::new(0.0, total_axial_y, 0.0)
    } else if let Some(fcfg) = active_funnel {
        let f_depth = fcfg.resolved_funnel_depth_m(scale);
        let f_flare = fcfg.resolved_flare_ratio();
        let funnel_w = eval_pre_entry_funnel_weight_with_depth(depth_m, f_depth);
        let (rx_f, rz_f) =
            eval_elliptical_funnel_radii(entry_rx, entry_rz, depth_m, f_depth, f_flare);
        let ell_f = eval_elliptical_radial_norm(dx, dz, rx_f, rz_f);
        let wall_u = (ell_f - 1.0).clamp(0.0, 1.0);
        let wall_smooth = wall_u * wall_u * (3.0 - 2.0 * wall_u);
        // Stronger pull along the narrower elliptical semi-axis; converges smoothly to 1.0 at entry.
        let base_kx = (entry_r_mean / entry_rx).clamp(0.5, 1.8);
        let base_kz = (entry_r_mean / entry_rz).clamp(0.5, 1.8);
        let entry_blend = if depth_m >= 0.0 { 1.0 } else { funnel_w };
        let kx = ((0.65 * base_kx + 0.35 * wall_smooth) * (1.0 - entry_blend) + entry_blend)
            .clamp(0.05, 1.0);
        let kz = ((0.65 * base_kz + 0.35 * wall_smooth) * (1.0 - entry_blend) + entry_blend)
            .clamp(0.05, 1.0);
        let w_rad = if radial_capture_rejected {
            0.0
        } else {
            funnel_w * hemi_weight
        };
        Vec3::new(
            radial_corr_local.x * w_rad * kx,
            axial_corr_local.y * approach_weight,
            radial_corr_local.z * w_rad * kz,
        )
    } else {
        (radial_corr_local + axial_corr_local) * approach_weight
    };

    // Optional unilateral keep-out hyperplane deflection (active during pre-entry approach and
    // smoothly tapered across `[0.0, 0.02 * scale]` into the cavity).
    if let Some(fcfg) = active_funnel {
        if let Some(ko_normal) = fcfg.keep_out_normal_local {
            let ko_depth_w = if depth_m <= 0.0 {
                approach_weight
            } else {
                let fade_span = (0.020 * scale).max(1e-4);
                let u = (1.0 - depth_m / fade_span).clamp(0.0, 1.0);
                u * u * (3.0 - 2.0 * u) * hemi_weight
            };
            if ko_depth_w > 1e-6 {
                let defl = eval_keep_out_deflection(tip_local, ko_normal, fcfg.keep_out_clearance_m);
                local_corr += defl * ko_depth_w;
            }
        }
        // Smooth entry-yield threshold surface brush pushback when lightly grazing before cavity opens.
        if entry_yield_threshold > 1e-5 && depth_m > 0.0 && yield_gate < 1.0 && !approach_hemi_rejected {
            let resist = (1.0 - yield_gate) * depth_m.min(yield_ref_depth_m) * 0.45 * hemi_weight;
            local_corr.y -= resist;
        }
    }

    let total_corr_world = corridor_rot * local_corr;
    let (probe_position_correction_world, corridor_delta_to_probe) =
        split_delta_by_yield(total_corr_world, input.probe_yield, input.corridor_yield);
    let corridor_position_correction_world = -corridor_delta_to_probe;

    let rub_intensity = if entry_contact {
        let speed_norm = (smoothed_axial_vel_mps.abs() / 0.45).clamp(0.0, 1.0);
        let speed_smooth = speed_norm * speed_norm * (3.0 - 2.0 * speed_norm);
        let strain_factor = (0.35 + 0.65 * radial_strain.clamp(0.0, 1.5) / 1.5).clamp(0.0, 1.0);
        (speed_smooth * strain_factor).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let deep_bulge_factor = if entry_contact {
        let t = ((normalized_depth - 0.35) / 0.65).clamp(0.0, 1.0);
        let smooth_ramp = t * t * (3.0 - 2.0 * t);
        (smooth_ramp * radial_strain.clamp(0.0, 1.5)).clamp(0.0, 1.5)
    } else {
        0.0
    };

    // 7. Hand-Grip Conforming (`stroke_drag` + `stroke_follow_through`).
    let grip_cfg = opts.hand_grip.or_else(|| {
        derived.map(|d| HandGripConformingConfig {
            stroke_drag: d.stroke_drag,
            stroke_follow_through: d.stroke_follow_through,
            max_offset_m: 0.035,
        })
    });
    let hand_grip = if let Some(cfg) = grip_cfg {
        let drag = sanitize_non_neg(cfg.stroke_drag, 0.35).clamp(0.0, 1.0);
        let ft = sanitize_non_neg(cfg.stroke_follow_through, 0.40).clamp(0.0, 1.0);
        let max_off = sanitize_non_neg(cfg.max_offset_m, 0.035).clamp(0.0, 0.12) * scale;
        let drag_offset_m = if entry_contact {
            (axial_velocity_mps * 0.025 * drag).clamp(-max_off, max_off)
        } else {
            0.0
        };
        let follow_through_offset_m = if let Some(st) = state {
            // Framerate-independent reversal velocity kick when axial stroke velocity changes or reverses.
            let delta_v = axial_velocity_mps - st.prev_axial_vel_mps;
            let is_reversal = st.prev_axial_vel_mps.abs() > 0.05
                && (st.prev_axial_vel_mps * axial_velocity_mps < 0.0
                    || axial_velocity_mps.abs() < st.prev_axial_vel_mps.abs());
            st.prev_axial_vel_mps = axial_velocity_mps;
            let v_kick = if entry_contact && is_reversal && delta_v.is_finite() {
                (-delta_v * 0.14 * ft).clamp(-0.9, 0.9)
            } else {
                0.0
            };
            let omega = 16.0f32;
            let zeta = 0.72f32;
            let denom = 1.0 + 2.0 * zeta * omega * dt + omega * omega * dt * dt;
            let v_next = (st.grip_follow_through_vel
                + v_kick
                - dt * omega * omega * st.grip_follow_through_m)
                / denom;
            let x_next = (st.grip_follow_through_m + dt * v_next).clamp(-max_off, max_off);
            if x_next.is_finite() && v_next.is_finite() {
                st.grip_follow_through_m = x_next;
                st.grip_follow_through_vel = v_next;
            }
            st.grip_follow_through_m
        } else {
            0.0
        };
        let total_axial = (drag_offset_m + follow_through_offset_m).clamp(-max_off, max_off);
        HandGripConformingOutput {
            grip_offset_world: corridor_inward_world * total_axial,
            drag_offset_m,
            follow_through_offset_m,
        }
    } else {
        HandGripConformingOutput::default()
    };

    // 8. Clean KinematicsTarget decoupled from soft-tissue XPBD compliance / recoil.
    let has_curve_bend = (input.corridor.curve_bend_deg[0].is_finite()
        && input.corridor.curve_bend_deg[0].abs() > 1e-4)
        || (input.corridor.curve_bend_deg[1].is_finite()
            && input.corridor.curve_bend_deg[1].abs() > 1e-4);
    let (c0_local, t0_local) = if build_target {
        eval_corridor_centerline_at_depth(
            opts.waypoints,
            input.corridor.curve_bend_deg,
            max_depth,
            0.0,
            scale,
            has_curve_bend,
        )
    } else {
        (Vec3::ZERO, Vec3::Y)
    };
    let t0_world = (corridor_rot * t0_local).normalize_or(corridor_inward_world);

    // Radial offset (meters) of the engaged target from the centerline, i.e. how much of the
    // radial play it is using; bounds the `.bsdf` wall push in 8b.
    let mut kin_radial_offset_m = 0.0_f32;
    let mut kinematics_target = if !build_target || approach_hemi_rejected || radial_capture_rejected {
        KinematicsTarget {
            centerline_world: probe_tip_pos,
            tangent_world: t0_world,
            target_rot_world: probe_base_rot,
            kinematic_weight: 0.0,
            is_engaged: false,
        }
    } else if depth_m >= 0.0 {
        // `kin_depth_m` is the authored depth clamped to `[min_depth, max_depth]`, with a positive
        // `min_depth` floor faded in from the entry plane (see `kinematic_target_depth_m`).
        let (c_local, t_local) = eval_corridor_centerline_at_depth(
            opts.waypoints,
            input.corridor.curve_bend_deg,
            max_depth,
            kin_depth_m,
            scale,
            has_curve_bend,
        );
        let c_world_exact = corridor_pos + corridor_rot * c_local;
        let t_world = (corridor_rot * t_local).normalize_or(t0_world);
        let radial_world = (probe_tip_pos - c_world_exact)
            - t_world * (probe_tip_pos - c_world_exact).dot(t_world);
        let centerline_world = if kin_play_max_m > 1e-6 && radial_world.length_squared() > 1e-12 {
            let radial_play_world = radial_world.clamp_length_max(kin_play_max_m);
            kin_radial_offset_m = radial_play_world.length();
            c_world_exact + radial_play_world
        } else {
            c_world_exact
        };
        let align_arc =
            corridor_safe_rotation_arc(probe_axis_world, t_world, probe_base_rot * Vec3::X);
        let mut arc = align_arc.normalize();
        if arc.w < 0.0 {
            arc = -arc;
        }
        // When engaged inside the corridor (`depth_m >= 0`) from the valid front hemisphere, align
        // `target_rot_world` smoothly and continuously with ZERO cliff at `aim_angle_deg` or at
        // `85°`: exact coaxial (`0°` margin) up to `55°` (covering all standing/tilted-head
        // feeding poses), then C^1 tapering a comfort margin up to `16°` across `[55°, 85°]` so
        // extreme mismatches (`6'5"` -> kneeling `5'0"`) stay ergonomic, then fading the pull out
        // across `[85°, 105°]` (see `coaxial_align_pull_weight`).
        let engaged_align_w =
            (coaxial_align_pull_weight(current_angle_deg) * hemi_weight).clamp(0.0, 1.0);
        let rot_w = cone_weight.max(engaged_align_w).clamp(0.0, 1.0);
        let rot_delta = Quat::IDENTITY.slerp(arc, rot_w).normalize();
        KinematicsTarget {
            centerline_world,
            tangent_world: t_world,
            target_rot_world: (rot_delta * probe_base_rot).normalize(),
            kinematic_weight: hemi_weight.clamp(0.0, 1.0),
            is_engaged: true,
        }
    } else if approach_weight > 1e-4 {
        // Radial-only pre-entry funnel. Axially the target stays on the authored depth (no lead,
        // stall or suction toward the opening); radially it converges from the raw tip offset to
        // the same bounded-play offset the engaged branch uses (>95% by 3.5 cm before entry), so
        // position and axial slope match the engaged branch at `depth_m = 0`. Expressed about the
        // entry frame `(C(0), T(0))`, exactly as the engaged branch is about `(C(d), T(d))`.
        let u_lead = (1.0 + depth_m / entry_capture_m).clamp(0.0, 1.0);
        let u_smooth = u_lead * u_lead * (3.0 - 2.0 * u_lead);
        let u_r = u_lead.sqrt();
        let u_rad = u_r * u_r * (3.0 - 2.0 * u_r);
        let c0_world = corridor_pos + corridor_rot * c0_local;
        let radial0_world =
            (probe_tip_pos - c0_world) - t0_world * (probe_tip_pos - c0_world).dot(t0_world);
        let radial0_play_world = if kin_play_max_m > 1e-6 && radial0_world.length_squared() > 1e-12
        {
            radial0_world.clamp_length_max(kin_play_max_m)
        } else {
            Vec3::ZERO
        };
        let p_lead =
            c0_world + t0_world * depth_m + radial0_world.lerp(radial0_play_world, u_rad);
        let t_lead = t0_world;
        let align_arc =
            corridor_safe_rotation_arc(probe_axis_world, t_lead, probe_base_rot * Vec3::X);
        let mut arc = align_arc.normalize();
        if arc.w < 0.0 {
            arc = -arc;
        }
        let pre_align_w =
            (u_smooth * coaxial_align_pull_weight(current_angle_deg) * hemi_weight).clamp(0.0, 1.0);
        let rot_w = cone_weight.max(pre_align_w).clamp(0.0, 1.0);
        let rot_delta = Quat::IDENTITY.slerp(arc, rot_w).normalize();
        KinematicsTarget {
            centerline_world: p_lead,
            tangent_world: t_lead,
            target_rot_world: (rot_delta * probe_base_rot).normalize(),
            kinematic_weight: approach_weight.clamp(0.0, 1.0),
            is_engaged: false,
        }
    } else {
        KinematicsTarget {
            centerline_world: probe_tip_pos,
            tangent_world: t0_world,
            target_rot_world: probe_base_rot,
            kinematic_weight: 0.0,
            is_engaged: false,
        }
    };

    // 8b. Optional `.bsdf` cavity signed-distance refinement (Tier 1 Body Contract):
    //     measure actual positive lumen radius at current centerline depth, refine `radial_strain`,
    //     and keep the probe surface of the engaged kinematic target inside the open lumen.
    let mut sdf_sampled = false;
    let mut sdf_clearance_m: Option<f32> = None;
    let mut sdf_lumen_radius_m: Option<f32> = None;
    let mut effective_radial_strain = radial_strain;
    if let Some((sdf_grid, parent_bone_world)) = opts.corridor_sdf {
        if let Some((c_dist, c_normal_world)) =
            sdf_grid.sample_world_scaled(parent_bone_world, scale, kinematics_target.centerline_world)
        {
            sdf_sampled = true;
            if c_dist > 0.003 {
                sdf_lumen_radius_m = Some(c_dist);
                if entry_contact {
                    let sdf_strain =
                        (effective_probe_radius_m / c_dist).clamp(0.0, 4.0) * yield_gate;
                    effective_radial_strain = effective_radial_strain.max(sdf_strain);
                }
            }
            // Wall push. The grid is sampled at the target itself (not at the raw authored tip,
            // which may sit deep in tissue on the far side of the target), the wall distance is
            // compared against the probe radius (not zero), and the push is radial only. It is
            // capped by the target's own offset from the lumen axis: the most it can do is return
            // the target to the centerline, never carry it across toward the opposite wall (a
            // probe wider than the lumen simply rides the centerline). It fades in past the entry
            // plane so it cannot step the target when the tip crosses it.
            let wall_deficit_m = kin_probe_radius_m - c_dist;
            if kinematics_target.is_engaged
                && wall_deficit_m > 0.0
                && kin_radial_offset_m > 1e-6
                && c_normal_world.is_finite()
            {
                let axis = kinematics_target.tangent_world;
                let radial_normal = c_normal_world - axis * c_normal_world.dot(axis);
                if let Some(push_dir) = radial_normal.try_normalize() {
                    let entry_fade = smoothstep01(depth_m / (ENTRY_ENGAGE_FADE_M * scale));
                    let push_m = wall_deficit_m.min(kin_radial_offset_m) * entry_fade;
                    kinematics_target.centerline_world += push_dir * push_m;
                }
            }
        }
        // Clearance telemetry stays on the raw authored tip (how far the open-loop animation
        // itself is from the wall); it no longer moves the target.
        if let Some((tip_dist, _)) =
            sdf_grid.sample_world_scaled(parent_bone_world, scale, probe_tip_pos)
        {
            sdf_sampled = true;
            sdf_clearance_m = Some(tip_dist - effective_probe_radius_m);
        }
    }

    let base = CorridorSolveOutput {
        probe_position_correction_world,
        corridor_position_correction_world,
        probe_target_rot_world,
        corridor_target_rot_world,
        clamped_depth_m,
        chain_bone_overrides,
        telemetry: CorridorContactTelemetry {
            depth_m,
            normalized_depth,
            radial_offset_m: [dx, dz],
            radial_strain: effective_radial_strain,
            axial_velocity_mps,
            entry_contact,
            effective_probe_radius_m,
            anticipated_radial_strain,
            smoothed_axial_vel_mps,
            is_sliding,
            stroke_drag_m: hand_grip.drag_offset_m,
            follow_through_m: hand_grip.follow_through_offset_m,
            rub_intensity,
            impact_impulse,
            deep_bulge_factor,
            capture_state,
        },
        kinematics_target,
    };

    (
        CorridorExtendedOutput {
            base,
            approach_weight,
            cone_locked,
            effective_cone_limit_deg,
            hand_grip,
            sdf_sampled,
            sdf_clearance_m,
            sdf_lumen_radius_m,
        },
        max_depth,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_corridor() -> CorridorGeometry {
        CorridorGeometry {
            entry_radius_m: 0.04,
            min_depth_m: 0.0,
            max_depth_m: 0.20,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 25.0,
        }
    }

    fn base_input() -> CorridorSolveInput {
        CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: default_corridor(),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.0), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, 0.05, 0.0),
            probe_radius_m: 0.02,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        }
    }

    #[test]
    fn curved_observation_matches_full_contact_and_rim() {
        let mut input = base_input();
        let path = [DepthWaypoint {
            depth_m: 0.08,
            offset_local: [0.01, 0.0, 0.015],
            radius_m: Some(0.025),
            ..Default::default()
        }];
        let opts = CorridorExtendedOptions { waypoints: &path, ..Default::default() };
        let taper = TaperedProbeSpec {
            segment_radii_tip_to_base_m: &[0.010, 0.018, 0.026],
            probe_length_m: 0.12,
            max_safe_dilation_m: Some(0.024),
        };
        let mut full = CorridorHysteresisState::default();
        let mut observed = CorridorHysteresisState::default();
        for y in [-0.01, 0.02, 0.08, 0.12, -0.02] {
            input.probe_tip_world.y = y;
            let expected = solve_corridor_contact_tapered(&input, &opts, Some(&taper), None, Some(&mut full));
            let (tel, rim, approach) = observe_corridor_contact_tapered(&input, &opts, Some(&taper), None, Some(&mut observed));
            assert_eq!(tel, expected.base.base.telemetry);
            assert_eq!(rim, expected.rim_radius_at_entry_m);
            assert_eq!(approach, expected.base.approach_weight);
            input.prev_depth_m = Some(tel.depth_m);
        }
    }

    #[test]
    fn approaching_before_entry_reports_no_contact_and_zero_normalized_depth() {
        let mut input = base_input();
        input.corridor.min_depth_m = -0.50;
        input.probe_tip_world = Vec3::new(0.0, -0.10, 0.0);

        let out = solve_corridor_contact(&input);
        assert!(!out.telemetry.entry_contact);
        assert!((out.telemetry.depth_m + 0.10).abs() < 1e-6);
        assert_eq!(out.telemetry.normalized_depth, 0.0);
        assert_eq!(out.telemetry.radial_strain, 0.0);
    }

    #[test]
    fn engaged_sliding_within_bounds_produces_zero_axial_pushback() {
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);

        let out = solve_corridor_contact(&input);
        assert!(out.telemetry.entry_contact);
        assert!((out.clamped_depth_m - 0.10).abs() < 1e-6);
        assert!((out.telemetry.normalized_depth - 0.5).abs() < 1e-6);
        assert!((out.telemetry.radial_strain - 0.5).abs() < 1e-6);
        assert!(out.probe_position_correction_world.y.abs() < 1e-6);
        assert!(out.corridor_position_correction_world.y.abs() < 1e-6);
    }

    #[test]
    fn depth_clamping_at_min_and_max_emits_axial_pushback() {
        // Below min_depth_m (engaged >= 0.0 -> full unattenuated axial pushback)
        let mut input_min = base_input();
        input_min.corridor.min_depth_m = 0.05;
        input_min.probe_tip_world = Vec3::new(0.0, 0.01, 0.0);
        let out_min = solve_corridor_contact(&input_min);
        assert!((out_min.clamped_depth_m - 0.05).abs() < 1e-6);
        assert!((out_min.probe_position_correction_world.y - 0.04).abs() < 1e-6);

        // Above max_depth_m
        let mut input_max = base_input();
        input_max.probe_tip_world = Vec3::new(0.0, 0.30, 0.0);
        let out_max = solve_corridor_contact(&input_max);
        assert!((out_max.clamped_depth_m - 0.20).abs() < 1e-6);
        assert!((out_max.probe_position_correction_world.y + 0.10).abs() < 1e-6);
        assert!((out_max.telemetry.normalized_depth - 1.0).abs() < 1e-6);
    }

    #[test]
    fn radial_centering_across_height_mismatch_splits_via_yield_weights() {
        // Simulate 5'0" vs 6'5" vertical (Z) and lateral (X) offset.
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.08, 0.10, 0.40);
        input.probe_yield = 0.25;
        input.corridor_yield = 0.75;

        let out = solve_corridor_contact(&input);
        assert!((out.telemetry.radial_offset_m[0] - 0.08).abs() < 1e-6);
        assert!((out.telemetry.radial_offset_m[1] - 0.40).abs() < 1e-6);

        // Probe receives 25% of (-0.08, 0, -0.40) -> (-0.02, 0, -0.10).
        assert!((out.probe_position_correction_world.x + 0.02).abs() < 1e-6);
        assert!((out.probe_position_correction_world.z + 0.10).abs() < 1e-6);

        // Corridor receives 75% in the opposite direction -> (+0.06, 0, +0.30).
        assert!((out.corridor_position_correction_world.x - 0.06).abs() < 1e-6);
        assert!((out.corridor_position_correction_world.z - 0.30).abs() < 1e-6);

        // Net gap closes to zero.
        let net_dx = input.probe_tip_world.x + out.probe_position_correction_world.x
            - (input.corridor_world.position[0] + out.corridor_position_correction_world.x);
        let net_dz = input.probe_tip_world.z + out.probe_position_correction_world.z
            - (input.corridor_world.position[2] + out.corridor_position_correction_world.z);
        assert!(net_dx.abs() < 1e-6);
        assert!(net_dz.abs() < 1e-6);
    }

    #[test]
    fn angular_cone_clamping_and_chain_spline_conformance() {
        let mut input = base_input();
        input.corridor.max_cone_deg = 15.0;
        input.corridor.curve_bend_deg = [30.0, 0.0];
        input.probe_yield = 0.5;
        input.corridor_yield = 0.5;
        // 45 deg tilt from +Y toward +X
        input.probe_base_world = TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.10, 0.10, 0.0);
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![10, 11, 12],
            segment_radii_m: vec![0.02, 0.018, 0.015],
            max_bend_per_joint_deg: 6.0,
            ..Default::default()
        });

        let out = solve_corridor_contact(&input);

        // After splitting 30 deg excess (45 - 15) equally, angle between rotated probe
        // axis and rotated corridor +Y should be clamped to 15 deg.
        let probe_delta = out.probe_target_rot_world * input.probe_base_world.rotation_quat().inverse();
        let new_probe_axis = probe_delta * (input.probe_tip_world - Vec3::ZERO).normalize();
        let new_corridor_inward = out.corridor_target_rot_world * Vec3::Y;
        let final_angle_deg = new_probe_axis.dot(new_corridor_inward).clamp(-1.0, 1.0).acos().to_degrees();
        assert!((final_angle_deg - 15.0).abs() < 1e-3);

        // Chain has 3 joints; requested 30 / 3 = 10 deg/joint, clamped to 6 deg/joint.
        assert_eq!(out.chain_bone_overrides.len(), 3);
        for ov in &out.chain_bone_overrides {
            assert_eq!(ov.local_translation, None);
            assert!((ov.weight - 1.0).abs() < 1e-6);
            let q = Quat::from_array(ov.local_rotation.expect("rotation present"));
            let (_axis, angle_rad) = q.to_axis_angle();
            assert!((angle_rad.to_degrees() - 6.0).abs() < 1e-3);
        }

        // Far negative depth attenuates chain weight to 0.0 (identity).
        let mut far_input = input.clone();
        far_input.probe_tip_world = Vec3::new(0.0, -0.50, 0.0);
        let far_out = solve_corridor_contact(&far_input);
        assert_eq!(far_out.chain_bone_overrides.len(), 3);
        for ov in &far_out.chain_bone_overrides {
            assert_eq!(ov.weight, 0.0);
            let q = Quat::from_array(ov.local_rotation.expect("rotation present"));
            assert!(q.angle_between(Quat::IDENTITY) < 1e-5);
        }
    }

    #[test]
    fn axial_velocity_sign_and_magnitude() {
        let mut input = base_input();
        input.dt = 0.05;
        input.prev_depth_m = Some(0.05);
        input.probe_tip_world = Vec3::new(0.0, 0.15, 0.0);

        let out_inward = solve_corridor_contact(&input);
        assert!((out_inward.telemetry.axial_velocity_mps - 2.0).abs() < 1e-5);

        input.prev_depth_m = Some(0.20);
        let out_outward = solve_corridor_contact(&input);
        assert!((out_outward.telemetry.axial_velocity_mps + 1.0).abs() < 1e-5);
    }

    #[test]
    fn scale_aware_corridor_clamps_and_scales_bounds() {
        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.0, 0.30, 0.0);
        input.probe_radius_m = 0.04;

        // 2x parent scale doubles max_depth (0.20 -> 0.40) and entry_radius (0.04 -> 0.08).
        let out_2x = solve_corridor_contact_scaled(&input, 2.0);
        assert!((out_2x.clamped_depth_m - 0.30).abs() < 1e-5);
        assert!((out_2x.telemetry.radial_strain - 0.5).abs() < 1e-5);

        // Extreme scales clamp to [0.25, 4.0].
        let out_tiny = solve_corridor_contact_scaled(&input, 0.01);
        // 0.25 * 0.20 = 0.05 max_depth
        assert!((out_tiny.clamped_depth_m - 0.05).abs() < 1e-5);

        let mut deep_input = base_input();
        deep_input.probe_tip_world = Vec3::new(0.0, 1.5, 0.0);
        let out_huge = solve_corridor_contact_scaled(&deep_input, 100.0);
        // 4.0 * 0.20 = 0.80 max_depth
        assert!((out_huge.clamped_depth_m - 0.80).abs() < 1e-5);
    }

    #[test]
    fn nan_and_zero_length_probe_guards_are_finite() {
        let mut input = base_input();
        // Zero-length probe (base == tip) and NaN scale/dt/radii.
        input.probe_base_world = TransformPod::IDENTITY;
        input.probe_tip_world = Vec3::ZERO;
        input.probe_radius_m = f32::NAN;
        input.dt = 0.0;
        input.prev_depth_m = Some(f32::INFINITY);
        input.corridor.entry_radius_m = f32::NAN;
        input.corridor.max_cone_deg = f32::NAN;

        let out = solve_corridor_contact_scaled(&input, f32::NAN);
        assert!(out.probe_position_correction_world.is_finite());
        assert!(out.corridor_position_correction_world.is_finite());
        assert!(out.probe_target_rot_world.is_finite());
        assert!(out.corridor_target_rot_world.is_finite());
        assert!(out.clamped_depth_m.is_finite());
        assert!(out.telemetry.radial_strain.is_finite());
        assert!(out.telemetry.effective_probe_radius_m.is_finite());
        assert!(out.telemetry.anticipated_radial_strain.is_finite());
        assert!(out.telemetry.axial_velocity_mps.is_finite());
        assert!(out.telemetry.smoothed_axial_vel_mps.is_finite());
        assert!(out.telemetry.stroke_drag_m.is_finite());
        assert!(out.telemetry.follow_through_m.is_finite());
        assert!(out.telemetry.rub_intensity.is_finite());
        assert!(out.telemetry.impact_impulse.is_finite());
        assert!(out.telemetry.deep_bulge_factor.is_finite());
    }

    #[test]
    fn distant_probe_never_teleports_and_approach_window_attenuates_smoothly() {
        let mut input = base_input();
        input.corridor.min_depth_m = 0.02;
        input.corridor.max_cone_deg = 15.0;
        input.probe_yield = 0.5;
        input.corridor_yield = 0.5;
        // 3 meters away laterally and axially, tilted 60 degrees -> must emit ZERO correction.
        input.probe_base_world = TransformPod::from_glam(Vec3::new(1.5, -3.5, 0.4), Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(1.8, -3.0, 0.4);

        let distant = solve_corridor_contact(&input);
        assert!(!distant.telemetry.entry_contact);
        assert_eq!(distant.telemetry.radial_strain, 0.0);
        assert_eq!(distant.probe_position_correction_world, Vec3::ZERO);
        assert_eq!(distant.corridor_position_correction_world, Vec3::ZERO);
        assert!(distant.probe_target_rot_world.angle_between(Quat::IDENTITY) < 1e-5);
        assert!(distant.corridor_target_rot_world.angle_between(Quat::IDENTITY) < 1e-5);

        // Mid-approach (`depth_m = -0.075`, halfway through `entry_capture_m = 0.15`):
        // smoothstep(0.5) == 0.5 attenuation.
        input.probe_tip_world = Vec3::new(0.04, -0.075, 0.0);
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;
        let mid = solve_corridor_contact(&input);
        assert!(!mid.telemetry.entry_contact);
        assert!(
            (mid.probe_position_correction_world.x + 0.02).abs() < 1e-4,
            "expected 0.5x attenuated radial correction -0.02, got {:?}",
            mid.probe_position_correction_world
        );
    }

    #[test]
    fn entry_contact_checks_radial_and_max_depth_and_interpolates_chain_radii() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.max_depth_m = 0.20;
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![10, 11, 12],
            // Base = 0.06m, Mid = 0.04m, Tip = 0.02m
            segment_radii_m: vec![0.06, 0.04, 0.02],
            max_bend_per_joint_deg: 10.0,
            ..Default::default()
        });

        // Radially outside `1.5 * entry_radius = 0.06m` -> no contact, radial_strain == 0.
        input.probe_tip_world = Vec3::new(0.08, 0.10, 0.0);
        let far_radial = solve_corridor_contact(&input);
        assert!(!far_radial.telemetry.entry_contact);
        assert_eq!(far_radial.telemetry.radial_strain, 0.0);

        // Beyond `max_depth + 0.02 = 0.22m` -> no contact, radial_strain == 0.
        input.probe_tip_world = Vec3::new(0.0, 0.25, 0.0);
        let over_deep = solve_corridor_contact(&input);
        assert!(!over_deep.telemetry.entry_contact);
        assert_eq!(over_deep.telemetry.radial_strain, 0.0);

        // Shallow entry (`depth = 0.0`, tip radius = 0.02m) -> strain = 0.02 / 0.04 = 0.5.
        input.probe_tip_world = Vec3::new(0.0, 0.0, 0.0);
        let shallow = solve_corridor_contact(&input);
        assert!(shallow.telemetry.entry_contact);
        assert!((shallow.telemetry.radial_strain - 0.5).abs() < 1e-5);

        // Mid depth (`depth = 0.10`, mid radius = 0.04m) -> strain = 0.04 / 0.04 = 1.0.
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);
        let mid = solve_corridor_contact(&input);
        assert!(mid.telemetry.entry_contact);
        assert!((mid.telemetry.radial_strain - 1.0).abs() < 1e-5);

        // Full depth (`depth = 0.20`, base radius = 0.06m) -> strain = 0.06 / 0.04 = 1.5.
        input.probe_tip_world = Vec3::new(0.0, 0.20, 0.0);
        let deep = solve_corridor_contact(&input);
        assert!(deep.telemetry.entry_contact);
        assert!((deep.telemetry.radial_strain - 1.5).abs() < 1e-5);
    }

    #[test]
    fn multi_waypoint_cubic_hermite_hysteresis_cone_hand_grip_and_3knob_biomechanics() {
        // 1. Multi-waypoint Cubic Hermite spline: straight entry [0..0.08m], then sharp upward curve at 0.18m.
        let waypoints = vec![
            DepthWaypoint {
                depth_m: 0.0,
                bone: Some("SKEL_Pelvis".into()),
                offset_local: [0.0, 0.0, 0.0],
                tangent_local: Some([0.0, 1.0, 0.0]),
                radius_m: Some(0.04),
                ..Default::default()
            },
            DepthWaypoint {
                depth_m: 0.08,
                bone: Some("SKEL_Spine0".into()),
                offset_local: [0.0, 0.0, 0.0],
                tangent_local: Some([0.0, 1.0, 0.0]),
                radius_m: Some(0.035),
                ..Default::default()
            },
            DepthWaypoint {
                depth_m: 0.18,
                bone: Some("SKEL_Spine1".into()),
                offset_local: [0.0, 0.0, 0.055],
                tangent_local: Some([0.0, 0.707, 0.707]),
                radius_m: Some(0.03),
                ..Default::default()
            },
        ];

        let mut input = base_input();
        input.probe_tip_world = Vec3::new(0.0, 0.14, 0.0);
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![100, 101, 102],
            segment_radii_m: vec![0.025, 0.022, 0.018],
            max_bend_per_joint_deg: 35.0,
            ..Default::default()
        });

        let opts = CorridorExtendedOptions {
            waypoints: &waypoints,
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 18.0,
                hold_aim_angle_deg: 32.0,
                approach_angle_deg: None,
            }),
            hand_grip: Some(HandGripConformingConfig {
                stroke_drag: 0.65,
                stroke_follow_through: 0.70,
                max_offset_m: 0.04,
            }),
            biomechanics: None,
            parent_scale: 1.0,
            ..Default::default()
        };
        let mut hyst = CorridorHysteresisState::default();
        let ext = solve_corridor_contact_extended(&input, &opts, Some(&mut hyst));
        assert!(ext.cone_locked);
        assert_eq!(ext.base.chain_bone_overrides.len(), 3);
        let ang = |ov: &BonePoseOverride| -> f32 {
            Quat::from_array(ov.local_rotation.unwrap())
                .to_axis_angle()
                .1
                .to_degrees()
        };
        let a0 = ang(&ext.base.chain_bone_overrides[0]);
        let a2 = ang(&ext.base.chain_bone_overrides[2]);
        // Non-uniform Hermite spline: entry joint stays nearly straight while distal joint bends strongly!
        assert!(
            a0 < 2.0 && a2 > 12.0,
            "expected non-uniform Hermite bend (straight entry, curved distal), got a0={a0:.2}, a2={a2:.2}"
        );

        // 2. Angular hysteresis cone locking (`aim = 18 deg`, `hold = 32 deg`):
        // Start unlocked at 24 deg -> must NOT lock!
        let mut hyst2 = CorridorHysteresisState::default();
        let mut aim_input = base_input();
        let set_angle = |inp: &mut CorridorSolveInput, deg: f32| {
            let rad = deg.to_radians();
            inp.probe_base_world = TransformPod::IDENTITY;
            inp.probe_tip_world = Vec3::new(0.10 * rad.sin(), 0.10 * rad.cos(), 0.0);
        };
        set_angle(&mut aim_input, 24.0);
        let r_unengaged = solve_corridor_contact_extended(&aim_input, &opts, Some(&mut hyst2));
        assert!(!r_unengaged.cone_locked, "24 deg > aim 18 deg must not acquire lock");

        // Align to 14 deg <= 18 deg -> acquires lock!
        set_angle(&mut aim_input, 14.0);
        let r_locked = solve_corridor_contact_extended(&aim_input, &opts, Some(&mut hyst2));
        assert!(r_locked.cone_locked, "14 deg <= aim 18 deg must acquire lock");

        // Tilt back out to 26 deg (18 < 26 <= 32) -> HOLDS lock via hysteresis!
        set_angle(&mut aim_input, 26.0);
        let r_held = solve_corridor_contact_extended(&aim_input, &opts, Some(&mut hyst2));
        assert!(r_held.cone_locked, "26 deg <= hold 32 deg must hold lock");

        // Exceed 36 deg > 32 deg -> releases lock!
        set_angle(&mut aim_input, 36.0);
        let r_released = solve_corridor_contact_extended(&aim_input, &opts, Some(&mut hyst2));
        assert!(!r_released.cone_locked, "36 deg > hold 32 deg must release lock");

        // 3. Hand-grip drag + stroke reversal follow-through!
        let mut grip_in = base_input();
        grip_in.dt = 1.0 / 60.0;
        grip_in.prev_depth_m = Some(0.08);
        grip_in.probe_tip_world = Vec3::new(0.0, 0.10, 0.0); // +1.2 m/s inward
        let g_fwd = solve_corridor_contact_extended(&grip_in, &opts, Some(&mut hyst));
        assert!(g_fwd.hand_grip.drag_offset_m > 0.005);

        grip_in.prev_depth_m = Some(0.10);
        grip_in.probe_tip_world = Vec3::new(0.0, 0.085, 0.0); // sudden reversal -0.9 m/s
        let g_rev = solve_corridor_contact_extended(&grip_in, &opts, Some(&mut hyst));
        assert!(g_rev.hand_grip.drag_offset_m < -0.005);
        assert!(g_rev.hand_grip.follow_through_offset_m.abs() > 1e-4);

        // 4. 3-knob high-level biomechanical defaults.
        let soft = CorridorBiomechanics {
            firmness: 0.1,
            friction: 0.2,
            responsiveness: 0.8,
        }
        .to_derived_tuning();
        let firm = CorridorBiomechanics {
            firmness: 0.9,
            friction: 0.85,
            responsiveness: 0.3,
        }
        .to_derived_tuning();
        assert!(soft.compliance > firm.compliance);
        assert!(firm.spring_freq_hz > soft.spring_freq_hz);
        assert!(firm.stroke_drag > soft.stroke_drag);
        assert!(soft.hold_aim_angle_deg > soft.aim_angle_deg);
        assert!(firm.hold_aim_angle_deg > firm.aim_angle_deg);
    }

    #[test]
    fn oriented_probe_axis_world_overrides_wrist_to_tip_chord_for_cone_alignment() {
        let mut input = base_input();
        input.corridor.max_cone_deg = 10.0;
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;
        // Wrist-to-tip chord is perfectly aligned with corridor +Y,
        // while the bottle's actual neck axis (`probe_axis_world`) is tilted 40 deg toward +Z!
        input.probe_base_world = TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.0), Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.0, 0.05, 0.0);

        let tilt_rad = 40.0_f32.to_radians();
        let neck_axis = Vec3::new(0.0, tilt_rad.cos(), tilt_rad.sin());
        // Pass unnormalized vector to verify normalization.
        let opts = CorridorExtendedOptions {
            probe_axis_world: Some(neck_axis * 3.5),
            ..Default::default()
        };

        // Without `probe_axis_world`, chord matches +Y -> zero rotation.
        let chord_out = solve_corridor_contact(&input);
        assert!(chord_out.probe_target_rot_world.angle_between(Quat::IDENTITY) < 1e-5);

        // With `probe_axis_world`, rotates the bottle neck by 30 deg (40 - 10) down toward +Y!
        let oriented_out = solve_corridor_contact_extended(&input, &opts, None);
        let rot_deg = oriented_out
            .base
            .probe_target_rot_world
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!(
            (rot_deg - 30.0).abs() < 1e-2,
            "expected 30 deg cone alignment on explicit probe_axis_world, got {rot_deg:.3}"
        );
        let aligned_neck = oriented_out.base.probe_target_rot_world * neck_axis;
        let final_angle_deg = aligned_neck.dot(Vec3::Y).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            (final_angle_deg - 10.0).abs() < 1e-2,
            "aligned neck axis must sit on 10 deg cone boundary, got {final_angle_deg:.3}"
        );

        // Zero or NaN `probe_axis_world` falls back safely to the chord.
        for bad_axis in [Vec3::ZERO, Vec3::splat(f32::NAN)] {
            let bad_opts = CorridorExtendedOptions {
                probe_axis_world: Some(bad_axis),
                ..Default::default()
            };
            let fb = solve_corridor_contact_extended(&input, &bad_opts, None);
            assert!(fb.base.probe_target_rot_world.is_finite());
            assert!(fb.base.probe_target_rot_world.angle_between(Quat::IDENTITY) < 1e-5);
        }
    }

    #[test]
    fn approach_funnel_clears_face_without_axial_suction_before_entry() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.12;
        input.corridor.max_cone_deg = 15.0;
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;
        // Approaching 6 cm in front of lips (`depth_m = -0.06 < 0`), offset laterally (+0.04 X)
        // and vertically (-0.03 Z), tilted 45 deg off axis.
        input.probe_base_world =
            TransformPod::from_glam(Vec3::new(0.04, -0.20, -0.03), Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.04, -0.06, -0.03);
        let tilted_axis = Vec3::new(
            45.0_f32.to_radians().sin(),
            45.0_f32.to_radians().cos(),
            0.0,
        );
        let opts = CorridorExtendedOptions {
            probe_axis_world: Some(tilted_axis),
            ..Default::default()
        };

        let out = solve_corridor_contact_extended(&input, &opts, None);
        assert!(out.approach_weight > 0.5 && out.approach_weight < 1.0);
        assert!(!out.base.telemetry.entry_contact);
        // Zero axial suction in front of the entry plane!
        assert!(
            out.base.probe_position_correction_world.y.abs() < 1e-6,
            "approaching probe (depth_m < 0 && min_depth >= 0) must NOT be sucked axially forward, got {:?}",
            out.base.probe_position_correction_world
        );
        // Still centers radially onto the centerline and aligns angle inside the funnel.
        assert!(out.base.probe_position_correction_world.x < -0.01);
        assert!(out.base.probe_position_correction_world.z > 0.01);
        assert!(
            out.base
                .probe_target_rot_world
                .angle_between(Quat::IDENTITY)
                .to_degrees()
                > 10.0,
            "cone alignment must still engage in the approach funnel"
        );

        // Once inside (`depth_m >= 0`) with `min_depth > 0`, axial clamping preserves `[min_depth, max_depth]`.
        let mut inside = input.clone();
        inside.corridor.min_depth_m = 0.04;
        inside.probe_tip_world = Vec3::new(0.0, 0.01, 0.0);
        let inside_out = solve_corridor_contact_extended(&inside, &opts, None);
        assert!((inside_out.base.probe_position_correction_world.y - 0.03).abs() < 1e-6);

        // When `min_depth < 0` explicitly, axial clamping below `min_depth` is preserved.
        let mut neg_min = input.clone();
        neg_min.corridor.min_depth_m = -0.04;
        neg_min.probe_tip_world = Vec3::new(0.0, -0.06, 0.0);
        let neg_min_out = solve_corridor_contact_extended(&neg_min, &opts, None);
        assert!(
            neg_min_out.base.probe_position_correction_world.y > 1e-3,
            "explicit min_depth < 0 preserves axial clamping"
        );
    }

    #[test]
    fn rigid_prop_taper_radii_and_smooth_anticipated_radial_strain() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.10;
        input.chain = None; // Rigid prop without chain_bones!

        // Bottle taper: base/body = 0.040m, shoulder = 0.028m, neck/cap = 0.016m.
        let taper = [0.040_f32, 0.028, 0.016];
        let opts = CorridorExtendedOptions {
            probe_segment_radii_m: &taper,
            ..Default::default()
        };

        // 1. Outside capture funnel (`depth_m = -0.25 <= -entry_capture_m`):
        //    effective_probe_radius_m == tip radius (0.016), anticipated_radial_strain == 0.
        input.probe_tip_world = Vec3::new(0.0, -0.25, 0.0);
        let far = solve_corridor_contact_extended(&input, &opts, None);
        assert!((far.base.telemetry.effective_probe_radius_m - 0.016).abs() < 1e-6);
        assert_eq!(far.base.telemetry.anticipated_radial_strain, 0.0);
        assert_eq!(far.base.telemetry.radial_strain, 0.0);

        // 2. Smooth anticipatory ramp across `[-0.15, 0.0]` before lip contact:
        let mut prev_ant = 0.0_f32;
        for d in [-0.12_f32, -0.075, -0.03, 0.0] {
            input.probe_tip_world = Vec3::new(0.0, d, 0.0);
            let step = solve_corridor_contact_extended(&input, &opts, None);
            assert!(
                (step.base.telemetry.effective_probe_radius_m - 0.016).abs() < 1e-6,
                "while approaching (depth={d}), effective_probe_radius_m must stay at tip radius 0.016"
            );
            assert!(
                step.base.telemetry.anticipated_radial_strain > prev_ant,
                "anticipated_radial_strain must ramp monotonically: prev={prev_ant}, now={} at d={d}",
                step.base.telemetry.anticipated_radial_strain
            );
            prev_ant = step.base.telemetry.anticipated_radial_strain;
        }
        // At lip touch (`depth = 0.0`), anticipated_radial_strain == radial_strain == 0.016 / 0.04 = 0.40!
        assert!((prev_ant - 0.40).abs() < 1e-5);

        // 3. Mid-insertion (`depth = 0.05`, `normalized_depth = 0.5`): shoulder radius = 0.028m -> strain = 0.70.
        input.probe_tip_world = Vec3::new(0.0, 0.05, 0.0);
        let mid = solve_corridor_contact_extended(&input, &opts, None);
        assert!(mid.base.telemetry.entry_contact);
        assert!((mid.base.telemetry.effective_probe_radius_m - 0.028).abs() < 1e-5);
        assert!((mid.base.telemetry.radial_strain - 0.70).abs() < 1e-5);
        assert!((mid.base.telemetry.anticipated_radial_strain - 0.70).abs() < 1e-5);

        // 4. Full insertion (`depth = 0.10`, `normalized_depth = 1.0`): body radius = 0.040m -> strain = 1.00.
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);
        let deep = solve_corridor_contact_extended(&input, &opts, None);
        assert!(deep.base.telemetry.entry_contact);
        assert!((deep.base.telemetry.effective_probe_radius_m - 0.040).abs() < 1e-5);
        assert!((deep.base.telemetry.radial_strain - 1.00).abs() < 1e-5);
        assert!((deep.base.telemetry.anticipated_radial_strain - 1.00).abs() < 1e-5);
    }

    #[test]
    fn pre_resolved_corridor_local_avoids_double_depth_and_corner_smoothing_shapes_arc() {
        // 1. Bone-anchored pre-resolved waypoint uses `offset_local` directly (no `d + off.y` double depth).
        let wp_resolved = DepthWaypoint {
            depth_m: 0.12,
            offset_local: [0.01, 0.12, 0.04],
            pre_resolved_corridor_local: true,
            ..Default::default()
        };
        let (pos_res, _) =
            sample_corridor_hermite_spline_at_depth(&[wp_resolved], [0.0, 0.0], 0.20, 0.12);
        assert!((pos_res - Vec3::new(0.01, 0.12, 0.04)).length() < 1e-5);

        let wp_relative = DepthWaypoint {
            depth_m: 0.12,
            offset_local: [0.01, 0.0, 0.04],
            pre_resolved_corridor_local: false,
            ..Default::default()
        };
        let (pos_rel, _) =
            sample_corridor_hermite_spline_at_depth(&[wp_relative], [0.0, 0.0], 0.20, 0.12);
        assert!((pos_rel - pos_res).length() < 1e-5);

        // 2. Corner smoothing: `0.0` = sharp linear turn with zero transverse bow; `1.8` > `1.0` arc width.
        let make_elbow = |smoothing: f32| {
            vec![
                DepthWaypoint {
                    depth_m: 0.0,
                    offset_local: [0.0, 0.0, 0.0],
                    corner_smoothing: Some(smoothing),
                    pre_resolved_corridor_local: true,
                    ..Default::default()
                },
                DepthWaypoint {
                    depth_m: 0.10,
                    offset_local: [0.0, 0.10, 0.0],
                    corner_smoothing: Some(smoothing),
                    pre_resolved_corridor_local: true,
                    ..Default::default()
                },
                DepthWaypoint {
                    depth_m: 0.20,
                    offset_local: [0.0, 0.10, 0.10],
                    corner_smoothing: Some(smoothing),
                    pre_resolved_corridor_local: true,
                    ..Default::default()
                },
            ]
        };

        let sharp = make_elbow(0.0);
        let (p_s0, t_s0) = sample_corridor_hermite_spline_at_depth(&sharp, [0.0, 0.0], 0.20, 0.05);
        let (p_s1, t_s1) = sample_corridor_hermite_spline_at_depth(&sharp, [0.0, 0.0], 0.20, 0.15);
        let (_, t_end) = sample_corridor_hermite_spline_at_depth(&sharp, [0.0, 0.0], 0.20, 0.20);
        assert!(p_s0.z.abs() < 1e-6, "sharp corner must stay straight on segment 0");
        assert!(t_s0.dot(Vec3::Y) > 0.999);
        assert!((p_s1.y - 0.10).abs() < 1e-6, "sharp corner must stay straight on segment 1");
        assert!(t_s1.dot(Vec3::Z) > 0.999);
        assert!(t_end.dot(Vec3::Z) > 0.999, "endpoint tangent with smoothing=0 must preserve chord");

        let std_arc = make_elbow(1.0);
        let wide_arc = make_elbow(1.8);
        let (p_std, _) = sample_corridor_hermite_spline_at_depth(&std_arc, [0.0, 0.0], 0.20, 0.05);
        let (p_wide, _) = sample_corridor_hermite_spline_at_depth(&wide_arc, [0.0, 0.0], 0.20, 0.05);
        assert!(p_std.z.abs() > 1e-3);
        assert!(
            p_wide.z.abs() > p_std.z.abs(),
            "corner_smoothing=1.8 should bow wider than 1.0: wide={}, std={}",
            p_wide.z,
            p_std.z
        );
    }

    #[test]
    fn continuous_waypoint_radius_interpolation_with_entry_anchor_and_scale() {
        let waypoints = vec![
            DepthWaypoint {
                depth_m: 0.10,
                radius_m: Some(0.02),
                ..Default::default()
            },
            DepthWaypoint {
                depth_m: 0.20,
                radius_m: Some(0.04),
                ..Default::default()
            },
        ];
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.max_depth_m = 0.20;
        input.probe_radius_m = 0.02;

        let opts = CorridorExtendedOptions {
            waypoints: &waypoints,
            parent_scale: 1.0,
            ..Default::default()
        };

        // Depth 0.0 -> auto-anchored entry_radius = 0.04 -> strain = 0.50.
        input.probe_tip_world = Vec3::new(0.0, 0.0, 0.0);
        let s0 = solve_corridor_contact_extended(&input, &opts, None);
        assert!((s0.base.telemetry.radial_strain - 0.50).abs() < 1e-5);

        // Depth 0.05 -> interpolated corridor radius = 0.03 -> strain = 0.02 / 0.03 = 2/3.
        input.probe_tip_world = Vec3::new(0.0, 0.05, 0.0);
        let s1 = solve_corridor_contact_extended(&input, &opts, None);
        assert!((s1.base.telemetry.radial_strain - (2.0 / 3.0)).abs() < 1e-4);

        // Depth 0.10 -> waypoint radius = 0.02 -> strain = 1.00.
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);
        let s2 = solve_corridor_contact_extended(&input, &opts, None);
        assert!((s2.base.telemetry.radial_strain - 1.00).abs() < 1e-5);

        // Depth 0.15 -> interpolated corridor radius = 0.03 -> strain = 2/3.
        input.probe_tip_world = Vec3::new(0.0, 0.15, 0.0);
        let s3 = solve_corridor_contact_extended(&input, &opts, None);
        assert!((s3.base.telemetry.radial_strain - (2.0 / 3.0)).abs() < 1e-4);

        // Scaled 2x: depth 0.10 is halfway to scaled waypoint at 0.20 -> radius = 0.06.
        input.probe_radius_m = 0.04;
        input.probe_tip_world = Vec3::new(0.0, 0.10, 0.0);
        let opts_2x = CorridorExtendedOptions {
            waypoints: &waypoints,
            parent_scale: 2.0,
            ..Default::default()
        };
        let s2x = solve_corridor_contact_extended(&input, &opts_2x, None);
        assert!((s2x.base.telemetry.radial_strain - (0.04 / 0.06)).abs() < 1e-4);
    }

    #[test]
    fn progressive_segment_lengths_and_bend_cone_range_chain_conformance() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.max_depth_m = 0.20;
        input.corridor.curve_bend_deg = [45.0, 0.0];
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![10, 11, 12],
            segment_radii_m: vec![0.025, 0.022, 0.018],
            max_bend_per_joint_deg: 6.0,
            segment_lengths_m: vec![0.06, 0.06, 0.06],
            bend_cone_range_deg: 18.0, // base = 6 deg, mid = 15 deg, tip = 24 deg
        });

        let ang = |ov: &BonePoseOverride| -> f32 {
            Quat::from_array(ov.local_rotation.unwrap())
                .to_axis_angle()
                .1
                .to_degrees()
        };

        // 1. Shallow insertion (`depth = 0.02`): only distal tip (`idx = 2`) is inside; proximal
        //    segments (`seg_depth <= -entry_radius`) stay weight 0 / identity.
        input.probe_tip_world = Vec3::new(0.0, 0.02, 0.0);
        let shallow = solve_corridor_contact(&input);
        assert_eq!(shallow.chain_bone_overrides[0].weight, 0.0);
        assert_eq!(shallow.chain_bone_overrides[1].weight, 0.0);
        assert!((shallow.chain_bone_overrides[2].weight - 1.0).abs() < 1e-6);
        assert!(ang(&shallow.chain_bone_overrides[0]) < 1e-4);
        assert!(ang(&shallow.chain_bone_overrides[1]) < 1e-4);

        // 2. Deep insertion (`depth = 0.20`): all 3 segments engage with progressive bend limits
        //    (base <= 6 deg, mid <= 15 deg, tip <= 24 deg).
        input.probe_tip_world = Vec3::new(0.0, 0.20, 0.0);
        let deep = solve_corridor_contact(&input);
        let a0 = ang(&deep.chain_bone_overrides[0]);
        let a1 = ang(&deep.chain_bone_overrides[1]);
        let a2 = ang(&deep.chain_bone_overrides[2]);
        assert!(a0 <= 6.01 && a0 > 5.0, "base joint should clamp near 6 deg, got {a0:.2}");
        assert!(a1 <= 15.01 && a1 > 10.0, "mid joint should bend more than base (<=15), got {a1:.2}");
        assert!(a2 <= 24.01 && a2 > a1, "tip joint should bend widest (<=24), got {a2:.2}");

        // 3. Incoming tilted probe aligns smoothly from `probe_base_rot` into straight corridor `+Y`.
        let mut tilted = input.clone();
        tilted.corridor.curve_bend_deg = [0.0, 0.0];
        let base_rot = Quat::from_rotation_z(20.0_f32.to_radians());
        tilted.probe_base_world = TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.0), base_rot);
        tilted.probe_tip_world = Vec3::new(0.0, 0.18, 0.0);
        let out_t = solve_corridor_contact(&tilted);
        let q0 = Quat::from_array(out_t.chain_bone_overrides[0].local_rotation.unwrap());
        let q1 = Quat::from_array(out_t.chain_bone_overrides[1].local_rotation.unwrap());
        let q2 = Quat::from_array(out_t.chain_bone_overrides[2].local_rotation.unwrap());
        let final_dir = (base_rot * q0 * q1 * q2) * Vec3::Y;
        assert!(
            final_dir.dot(Vec3::Y) > 0.999,
            "chain must align tilted incoming probe_base_rot into corridor +Y, got {final_dir:?}"
        );
    }

    #[test]
    fn approach_angle_deg_rejects_rear_hemisphere_capture() {
        let mut input = base_input();
        input.chain = Some(ChainProbeGeometry {
            chain_bone_ids: vec![10, 11],
            segment_radii_m: vec![0.02, 0.018],
            max_bend_per_joint_deg: 15.0,
            ..Default::default()
        });
        input.corridor.curve_bend_deg = [25.0, 0.0];

        let opts = CorridorExtendedOptions {
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 25.0,
                hold_aim_angle_deg: 40.0,
                approach_angle_deg: Some(100.0),
            }),
            probe_axis_world: Some(Vec3::Y),
            ..Default::default()
        };

        // Probe base behind the corridor (`y = +0.20` -> 180 deg from outward normal `-Y`).
        input.probe_base_world = TransformPod::from_glam(Vec3::new(0.0, 0.20, 0.0), Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.02, 0.05, 0.0);
        let mut st = CorridorHysteresisState::default();
        let rear = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert!(!rear.cone_locked);
        assert_eq!(rear.approach_weight, 0.0);
        assert!(!rear.base.telemetry.entry_contact);
        assert_eq!(rear.base.probe_position_correction_world, Vec3::ZERO);
        assert_eq!(rear.base.telemetry.anticipated_radial_strain, 0.0);
        assert!(rear.base.chain_bone_overrides.iter().all(|o| o.weight == 0.0));

        // Probe base in front (`y = -0.20` -> 0 deg from outward normal `-Y`) engages cleanly.
        input.probe_base_world = TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.0), Quat::IDENTITY);
        let front = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert!(front.cone_locked);
        assert!((front.approach_weight - 1.0).abs() < 1e-6);
        assert!(front.base.telemetry.entry_contact);
    }

    #[test]
    fn select_best_corridor_aim_weighted_arbitration_and_lock_hysteresis() {
        let geom = default_corridor();
        let candidates = [
            CorridorCandidate {
                id: "corridor_a",
                corridor_world: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
                corridor: geom.clone(),
                approach_angle_deg: 100.0,
                aim_angle_deg: 25.0,
                hold_aim_angle_deg: 40.0,
            },
            CorridorCandidate {
                id: "corridor_b",
                corridor_world: TransformPod::from_glam(
                    Vec3::new(0.0, 0.0, 0.08),
                    Quat::from_rotation_x(20.0_f32.to_radians()),
                ),
                corridor: geom.clone(),
                approach_angle_deg: 100.0,
                aim_angle_deg: 25.0,
                hold_aim_angle_deg: 40.0,
            },
            // Rear-hemisphere candidate facing opposite direction must never be selected.
            CorridorCandidate {
                id: "corridor_backside",
                corridor_world: TransformPod::from_glam(
                    Vec3::new(0.0, 0.0, 0.04),
                    Quat::from_rotation_z(std::f32::consts::PI),
                ),
                corridor: geom,
                approach_angle_deg: 100.0,
                aim_angle_deg: 25.0,
                hold_aim_angle_deg: 40.0,
            },
        ];

        let cfg = CorridorSelectionConfig::default();
        let base = TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.04), Quat::IDENTITY);
        let tip = Vec3::new(0.0, -0.02, 0.04);

        // Aiming straight `+Y` selects `corridor_a`.
        let r1 = select_best_corridor(base, tip, Some(Vec3::Y), &candidates, None, &cfg);
        assert_eq!(r1.selected_id.as_deref(), Some("corridor_a"));
        assert!(r1.aim_angle_deg < 1e-3);
        assert!(r1.score.is_finite() && r1.score > 2.0);

        // Slight 12 deg tilt toward `corridor_b` while locked on `corridor_a` stays sticky (anti-chatter).
        let axis_12 = Quat::from_rotation_x(12.0_f32.to_radians()) * Vec3::Y;
        let r_hold =
            select_best_corridor(base, tip, Some(axis_12), &candidates, Some("corridor_a"), &cfg);
        assert_eq!(r_hold.selected_id.as_deref(), Some("corridor_a"));

        // Clear 35 deg re-aim toward `corridor_b` overcomes lock bonus and switches cleanly.
        let axis_35 = Quat::from_rotation_x(35.0_f32.to_radians()) * Vec3::Y;
        let r_switch =
            select_best_corridor(base, tip, Some(axis_35), &candidates, Some("corridor_a"), &cfg);
        assert_eq!(r_switch.selected_id.as_deref(), Some("corridor_b"));

        // Aiming backwards (`-Y`) rejects every candidate.
        let r_none = select_best_corridor(base, tip, Some(-Vec3::Y), &candidates, None, &cfg);
        assert_eq!(r_none.selected_id, None);
    }

    #[test]
    fn motion_smoothing_sliding_hysteresis_peak_impact_and_deep_bulge_telemetry() {
        let mut input = base_input();
        input.dt = 1.0 / 60.0;
        let opts = CorridorExtendedOptions {
            hand_grip: Some(HandGripConformingConfig::default()),
            ..Default::default()
        };
        let mut st = CorridorHysteresisState::default();

        // 1. Inward thrust from 0.02 -> 0.14 in 6 steps (+1.2 m/s): activates sliding, drag, rub.
        let mut prev_d = 0.02_f32;
        for step in 1..=6 {
            let d = 0.02 + step as f32 * 0.02;
            input.prev_depth_m = Some(prev_d);
            input.probe_tip_world = Vec3::new(0.0, d, 0.0);
            let out = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
            assert_eq!(out.base.telemetry.impact_impulse, 0.0);
            prev_d = d;
        }
        assert!(st.smoothed_axial_vel_mps > 0.5);
        assert!(st.is_sliding);

        // 2. Peak-depth reversal (0.14 -> 0.13, -0.6 m/s) fires one-shot impact impulse + follow-through.
        input.prev_depth_m = Some(0.14);
        input.probe_tip_world = Vec3::new(0.0, 0.13, 0.0);
        let rev = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert!(
            rev.base.telemetry.impact_impulse > 0.2,
            "peak-depth reversal should fire impact_impulse, got {}",
            rev.base.telemetry.impact_impulse
        );
        assert!(rev.base.telemetry.is_sliding);
        assert!(rev.base.telemetry.rub_intensity > 0.0);
        assert!(rev.base.telemetry.follow_through_m.abs() > 1e-4);

        // 3. Immediate second stroke+reversal within 0.15s cooldown is suppressed.
        input.prev_depth_m = Some(0.13);
        input.probe_tip_world = Vec3::new(0.0, 0.15, 0.0);
        let _ = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        input.prev_depth_m = Some(0.15);
        input.probe_tip_world = Vec3::new(0.0, 0.14, 0.0);
        let sup = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert_eq!(sup.base.telemetry.impact_impulse, 0.0);

        // 4. Sliding stop debounce: remains `is_sliding` across a short stall (<0.12s), then clears.
        input.dt = 0.02;
        input.prev_depth_m = Some(0.14);
        input.probe_tip_world = Vec3::new(0.0, 0.14, 0.0);
        // Settle EMA below 0.025 m/s while checking debounce grace prevents instant drop.
        let mut saw_grace_hold = false;
        let mut cleared_sliding = false;
        for _ in 0..25 {
            let s = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
            if s.base.telemetry.smoothed_axial_vel_mps.abs() <= 0.025
                && s.base.telemetry.is_sliding
            {
                saw_grace_hold = true;
            }
            if !s.base.telemetry.is_sliding {
                cleared_sliding = true;
                break;
            }
        }
        assert!(saw_grace_hold, "is_sliding must hold during 0.12s grace window");
        assert!(cleared_sliding, "is_sliding must deactivate after >= 0.12s stall");

        // 5. Deep bulge factor ramps smoothly over normalized_depth in [0.35, 1.0].
        input.prev_depth_m = Some(0.05);
        input.probe_tip_world = Vec3::new(0.0, 0.05, 0.0); // normalized_depth = 0.25 <= 0.35
        let b_shallow = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert_eq!(b_shallow.base.telemetry.deep_bulge_factor, 0.0);

        input.prev_depth_m = Some(0.14);
        input.probe_tip_world = Vec3::new(0.0, 0.14, 0.0); // normalized_depth = 0.70
        let b_mid = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert!(b_mid.base.telemetry.deep_bulge_factor > 0.2);

        // 6. Bottom-out impact after cooldown has expired (0.14 -> 0.20 in 0.05s = +1.2 m/s).
        input.dt = 0.05;
        input.prev_depth_m = Some(0.14);
        input.probe_tip_world = Vec3::new(0.0, 0.20, 0.0);
        let bottom = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert!(bottom.base.telemetry.impact_impulse > 0.5);
        assert!((bottom.base.telemetry.deep_bulge_factor - 0.50).abs() < 1e-5);

        // Immediate withdrawal from bottom-out must not double-trigger.
        input.prev_depth_m = Some(0.20);
        input.probe_tip_world = Vec3::new(0.0, 0.18, 0.0);
        let after_bottom = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        assert_eq!(after_bottom.base.telemetry.impact_impulse, 0.0);
    }

    #[test]
    fn resolve_semantic_landmark_world_handles_live_facial_pelvis_hand_and_fallbacks() {
        use backlot_bridge::{default_biped_bones, EntityHandle, SkeletonMetrics};

        let skel = SkeletonMetrics::preset_average();
        let root_rot = Quat::from_rotation_z(35.0_f32.to_radians());
        let root = TransformPod::from_glam(Vec3::new(1.5, -2.0, 0.0), root_rot);
        let mut bones = default_biped_bones(root, skel);

        let head_tf = bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_HEAD).then_some(tf))
            .expect("SKEL_Head present");
        let head_pos = head_tf.position_vec3();
        let head_rot = head_tf.rotation_quat();

        // Populate live facial sub-skeleton role bones and PH_R_Hand socket.
        let lip_upper_w = head_pos + head_rot * Vec3::new(0.0, -0.095, -0.040);
        let lip_lower_w = head_pos + head_rot * Vec3::new(0.0, -0.091, -0.050);
        let corner_l_w = head_pos + head_rot * Vec3::new(0.028, -0.082, -0.044);
        let corner_r_w = head_pos + head_rot * Vec3::new(-0.028, -0.082, -0.046);
        // Low overhanging nose tip to test nose-clearance orthogonalization.
        let nose_tip_w = head_pos + head_rot * Vec3::new(0.0, -0.118, -0.029);
        let jaw_w = head_pos + head_rot * Vec3::new(0.0, -0.015, -0.018);

        let r_hand_tf = bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_R_HAND).then_some(tf))
            .expect("SKEL_R_Hand present");
        let ph_r_pos =
            r_hand_tf.position_vec3() + r_hand_tf.rotation_quat() * Vec3::new(-0.050, -0.019, -0.049);

        bones.push((
            resolve_bone_id("@role:face.lip_upper"),
            TransformPod::from_glam(lip_upper_w, head_rot),
        ));
        bones.push((
            resolve_bone_id("@role:face.lip_lower"),
            TransformPod::from_glam(lip_lower_w, head_rot),
        ));
        bones.push((
            resolve_bone_id("@role:face.lip_corner_l"),
            TransformPod::from_glam(corner_l_w, head_rot),
        ));
        bones.push((
            resolve_bone_id("@role:face.lip_corner_r"),
            TransformPod::from_glam(corner_r_w, head_rot),
        ));
        bones.push((
            resolve_bone_id("@role:face.nose_tip"),
            TransformPod::from_glam(nose_tip_w, head_rot),
        ));
        bones.push((
            resolve_bone_id("@role:face.jaw"),
            TransformPod::from_glam(jaw_w, head_rot),
        ));
        bones.push((PH_R_HAND, TransformPod::from_glam(ph_r_pos, r_hand_tf.rotation_quat())));

        let bone_count = bones.len() as u16;
        let actor = ActorSnapshot {
            handle: EntityHandle::new(1, 1),
            actor_seed: 1,
            archetype_hash: 0,
            root,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: skel,
            bone_slice: (0, bone_count),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: Default::default(),
            wearables: Default::default(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
        };
        let world = WorldSnapshot {
            actors: vec![actor.clone()],
            bones,
            ..Default::default()
        };

        let fb_pos = Vec3::new(9.0, 9.0, 9.0);
        let fb_rot = Quat::IDENTITY;

        // 1. Live `face.mouth_center`: exact lip midpoint, right-handed basis, clears overhanging nose.
        let mouth = resolve_semantic_landmark_world(&world, &actor, "face.mouth_center", fb_pos, fb_rot);
        assert!(mouth.used_live_facial_bones);
        let expected_mid = 0.5 * (lip_upper_w + lip_lower_w);
        assert!((mouth.position_world - expected_mid).length() < 1e-5);
        assert!((mouth.rotation_world * Vec3::Y - mouth.inward_axis_world).length() < 1e-5);
        assert!((mouth.outward_normal_world + mouth.inward_axis_world).length() < 1e-5);
        // Check approach ray (`mouth + t * outward`) clears `nose_tip_w` with >= 22 mm perpendicular margin!
        let to_nose = nose_tip_w - mouth.position_world;
        let t_star = to_nose.dot(mouth.outward_normal_world).max(0.0);
        let nose_clearance_m = (to_nose - mouth.outward_normal_world * t_star).length();
        assert!(
            nose_clearance_m >= 0.020,
            "mouth approach ray must clear overhanging nose tip, got clearance={:.1} mm",
            nose_clearance_m * 1000.0
        );

        // 2. Live `face.nose_tip` and `face.jaw_hinge`.
        let nose = resolve_semantic_landmark_world(&world, &actor, "face.nose_tip", fb_pos, fb_rot);
        assert!(nose.used_live_facial_bones);
        assert!((nose.position_world - nose_tip_w).length() < 1e-5);

        let jaw = resolve_semantic_landmark_world(&world, &actor, "face.jaw_hinge", fb_pos, fb_rot);
        assert!(jaw.used_live_facial_bones);
        assert!((jaw.position_world - jaw_w).length() < 1e-5);

        // 3. `pelvis.corridor_entry` resolves anteriorly in front of pelvis.
        let pelvis = resolve_semantic_landmark_world(&world, &actor, "pelvis.corridor_entry", fb_pos, fb_rot);
        assert!(!pelvis.used_live_facial_bones);
        let pelvis_bone = world.bones_for(&actor)
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_PELVIS).then_some(tf))
            .unwrap();
        let pelvis_local_off = pelvis_bone.rotation_quat().inverse()
            * (pelvis.position_world - pelvis_bone.position_vec3());
        assert!(pelvis_local_off.y < -0.04, "pelvis corridor entry must lie anteriorly (-Y)");

        // 4. `hand.prop_socket_r` hits live `PH_R_Hand`, `hand.prop_socket_l` estimates from `SKEL_L_Hand`.
        let sock_r = resolve_semantic_landmark_world(&world, &actor, "hand.prop_socket_r", fb_pos, fb_rot);
        assert!((sock_r.position_world - ph_r_pos).length() < 1e-5);
        let sock_l = resolve_semantic_landmark_world(&world, &actor, "hand.prop_socket_l", fb_pos, fb_rot);
        assert!((sock_l.position_world - fb_pos).length() > 1.0);

        // 5. Fallback cleanly when live facial bones are absent.
        let bare_world = WorldSnapshot {
            actors: vec![ActorSnapshot {
                bone_slice: (0, 22),
                ..actor.clone()
            }],
            bones: default_biped_bones(root, skel),
            ..Default::default()
        };
        let mouth_fb = resolve_semantic_landmark_world(
            &bare_world,
            &bare_world.actors[0],
            "face.mouth_center",
            fb_pos,
            fb_rot,
        );
        assert!(!mouth_fb.used_live_facial_bones);
        assert_eq!(mouth_fb.position_world, fb_pos);
        assert_eq!(mouth_fb.rotation_world, fb_rot);
    }

    #[test]
    fn quadratic_pre_entry_funnel_xpbd_compliance_and_coupled_axial_damping_are_c1_smooth() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.04;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.16;
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;

        let soft_bio = CorridorBiomechanics {
            firmness: 0.15,
            friction: 0.75,
            responsiveness: 0.6,
        };
        let firm_bio = CorridorBiomechanics {
            firmness: 0.90,
            friction: 0.75,
            responsiveness: 0.6,
        };

        // 1. Quadratic pre-entry capture funnel over [-0.08, 0.0]: C^1 smooth, zero jumps, zero axial suction.
        assert_eq!(eval_pre_entry_funnel_weight(-0.08, 1.0), 0.0);
        assert!((eval_pre_entry_funnel_weight(-0.04, 1.0) - 0.5).abs() < 1e-6);
        assert_eq!(eval_pre_entry_funnel_weight(0.0, 1.0), 1.0);
        assert!(eval_pre_entry_funnel_radius(0.04, -0.08, 1.0) > eval_pre_entry_funnel_radius(0.04, -0.04, 1.0));
        assert!((eval_pre_entry_funnel_radius(0.04, 0.0, 1.0) - 0.04).abs() < 1e-6);

        let opts_soft = CorridorExtendedOptions {
            biomechanics: Some(soft_bio),
            parent_scale: 1.0,
            ..Default::default()
        };
        let mut prev_corr: Option<Vec3> = None;
        let mut max_step_delta = 0.0_f32;
        for i in 0..=120 {
            let d = -0.10 + (i as f32 / 120.0) * 0.14; // -0.10 m -> +0.04 m (crosses -0.08 and 0.0!)
            input.probe_tip_world = Vec3::new(0.03, d, 0.0);
            input.prev_depth_m = Some(d - 0.002);
            let out = solve_corridor_contact_extended(&input, &opts_soft, None);
            if d < 0.0 {
                assert!(
                    out.base.probe_position_correction_world.y.abs() < 1e-6,
                    "pre-entry funnel must never suck probe axially at d={d:.4}"
                );
            }
            if d <= -0.08 {
                assert!(
                    out.base.probe_position_correction_world.x.abs() < 1e-6,
                    "outside [-0.08, 0.0] funnel must emit zero radial pull at d={d:.4}"
                );
            }
            if let Some(prev) = prev_corr {
                max_step_delta =
                    max_step_delta.max((out.base.probe_position_correction_world - prev).length());
            }
            prev_corr = Some(out.base.probe_position_correction_world);
        }
        assert!(
            max_step_delta < 0.003,
            "pre-entry funnel + XPBD + axial damping sweep must have zero discontinuous jumps (max_delta={max_step_delta:.5}m)"
        );

        // 2. XPBD compliance radial centering: firmer tissue yields strictly stronger radial pull,
        //    and multi-step convergence stays consistent across 30 Hz, 60 Hz, and 120 Hz!
        let k_soft_60 = compute_xpbd_radial_stiffness(soft_bio.firmness, 1.0 / 60.0);
        let k_firm_60 = compute_xpbd_radial_stiffness(firm_bio.firmness, 1.0 / 60.0);
        let k_rigid = compute_xpbd_radial_stiffness(1.0, 1.0 / 60.0);
        assert!(k_soft_60 < k_firm_60 && (k_rigid - 1.0).abs() < 1e-6);

        let simulate_radial_after_1_30th_sec = |hz: usize| -> f32 {
            let dt = 1.0 / hz as f32;
            let steps = hz / 30;
            let mut x = 0.03_f32;
            let mut inp = base_input();
            inp.dt = dt;
            let opts = CorridorExtendedOptions {
                biomechanics: Some(CorridorBiomechanics {
                    firmness: 0.4,
                    friction: 0.3,
                    responsiveness: 0.5,
                }),
                parent_scale: 1.0,
                ..Default::default()
            };
            for _ in 0..steps {
                inp.probe_tip_world = Vec3::new(x, 0.06, 0.0);
                let out = solve_corridor_contact_extended(&inp, &opts, None);
                x += out.base.probe_position_correction_world.x;
            }
            x
        };
        let x30 = simulate_radial_after_1_30th_sec(30);
        let x60 = simulate_radial_after_1_30th_sec(60);
        let x120 = simulate_radial_after_1_30th_sec(120);
        assert!(
            (x30 - x60).abs() < 0.005 && (x60 - x120).abs() < 0.005,
            "XPBD compliance should remain framerate-consistent: x30={x30:.5}, x60={x60:.5}, x120={x120:.5}"
        );

        // 3. Coupled axial velocity/friction damping opposes inward motion and scales with friction.
        let mut damp_in = base_input();
        damp_in.dt = 1.0 / 60.0;
        damp_in.prev_depth_m = Some(0.05);
        damp_in.probe_tip_world = Vec3::new(0.0, 0.07, 0.0); // +1.2 m/s inward
        let low_fric = solve_corridor_contact_extended(
            &damp_in,
            &CorridorExtendedOptions {
                biomechanics: Some(CorridorBiomechanics {
                    firmness: 0.5,
                    friction: 0.1,
                    responsiveness: 0.6,
                }),
                parent_scale: 1.0,
                ..Default::default()
            },
            None,
        );
        let high_fric = solve_corridor_contact_extended(
            &damp_in,
            &CorridorExtendedOptions {
                biomechanics: Some(CorridorBiomechanics {
                    firmness: 0.5,
                    friction: 0.95,
                    responsiveness: 0.6,
                }),
                parent_scale: 1.0,
                ..Default::default()
            },
            None,
        );
        assert!(
            high_fric.base.probe_position_correction_world.y
                < low_fric.base.probe_position_correction_world.y
                && high_fric.base.probe_position_correction_world.y < -1e-4,
            "higher friction must produce stronger opposing axial damping: low={:?}, high={:?}",
            low_fric.base.probe_position_correction_world.y,
            high_fric.base.probe_position_correction_world.y
        );
    }

    #[test]
    fn elliptical_funnel_keep_out_hyperplane_and_entry_yield_threshold() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.030;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.16;
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;
        let opts = CorridorExtendedOptions {
            parent_scale: 1.0,
            ..Default::default()
        };

        // 1. Default CorridorFunnelConfig is bit-exact with legacy circular solve (`funnel = None`).
        input.probe_tip_world = Vec3::new(0.020, -0.04, 0.015);
        let legacy = solve_corridor_contact_extended(&input, &opts, None);
        let default_funnel = CorridorFunnelConfig::default();
        assert!(default_funnel.is_legacy_isotropic());
        let with_default =
            solve_corridor_contact_with_funnel(&input, &opts, Some(&default_funnel), None);
        assert_eq!(legacy, with_default);

        // 2. Elliptical pre-entry funnel (narrow X = 14 mm, tall Z = 36 mm, depth = 120 mm, flare = 3.0).
        let ell_funnel = CorridorFunnelConfig {
            entry_radius_x_m: 0.014,
            entry_radius_z_m: 0.036,
            funnel_depth_m: 0.12,
            funnel_flare_ratio: 3.0,
            keep_out_normal_local: None,
            keep_out_clearance_m: 0.0,
            entry_yield_threshold: 0.0,
            radial_capture_radius_m: 0.0,
        };
        let (rx_outer, rz_outer) = eval_elliptical_funnel_radii(0.014, 0.036, -0.12, 0.12, 3.0);
        assert!((rx_outer - 0.042).abs() < 1e-6);
        assert!((rz_outer - 0.108).abs() < 1e-6);
        // At equal 25 mm offset inside funnel (`depth = -0.05`): narrow X axis receives strictly stronger pull than tall Z!
        input.probe_tip_world = Vec3::new(0.025, -0.05, 0.025);
        let ell_out = solve_corridor_contact_with_funnel(&input, &opts, Some(&ell_funnel), None);
        assert!(
            ell_out.base.probe_position_correction_world.x.abs()
                > ell_out.base.probe_position_correction_world.z.abs(),
            "narrow X axis must pull harder than tall Z axis: corr={:?}",
            ell_out.base.probe_position_correction_world
        );

        // Elliptical entry_contact boundary: 30 mm along tall Z is inside (30 / 36 = 0.83 <= 1.5),
        // while 30 mm along narrow X is outside (30 / 14 = 2.14 > 1.5)!
        input.probe_tip_world = Vec3::new(0.0, 0.04, 0.030);
        let inside_z = solve_corridor_contact_with_funnel(&input, &opts, Some(&ell_funnel), None);
        assert!(inside_z.base.telemetry.entry_contact);
        input.probe_tip_world = Vec3::new(0.030, 0.04, 0.0);
        let outside_x = solve_corridor_contact_with_funnel(&input, &opts, Some(&ell_funnel), None);
        assert!(!outside_x.base.telemetry.entry_contact);

        // 3. Unilateral keep-out hyperplane (safe normal = -Z, clearance = 22 mm, e.g. nose overhang above +Z).
        let ko_funnel = CorridorFunnelConfig {
            keep_out_normal_local: Some([0.0, 0.0, -1.0]),
            keep_out_clearance_m: 0.022,
            funnel_depth_m: 0.10,
            ..Default::default()
        };
        // Safe side (`z = -0.030`, signed_clear = +0.030 >= 0.022): zero keep-out deflection.
        let defl_safe = eval_keep_out_deflection(Vec3::new(0.0, -0.04, -0.030), [0.0, 0.0, -1.0], 0.022);
        assert_eq!(defl_safe, Vec3::ZERO);
        // Forbidden side (`z = +0.015`, signed_clear = -0.015 < 0.022): pushes strongly along -Z!
        let defl_hit = eval_keep_out_deflection(Vec3::new(0.0, -0.04, 0.015), [0.0, 0.0, -1.0], 0.022);
        assert!(defl_hit.z < -0.030, "expected strong -Z keep-out deflection, got {defl_hit:?}");

        input.probe_tip_world = Vec3::new(0.0, -0.04, 0.015);
        let ko_no = solve_corridor_contact_with_funnel(&input, &opts, None, None);
        let ko_yes = solve_corridor_contact_with_funnel(&input, &opts, Some(&ko_funnel), None);
        assert!(
            ko_yes.base.probe_position_correction_world.z
                < ko_no.base.probe_position_correction_world.z - 0.01,
            "keep-out hyperplane must add downward -Z clearance: no={:?}, yes={:?}",
            ko_no.base.probe_position_correction_world,
            ko_yes.base.probe_position_correction_world
        );

        // 4. Smooth entry-yield threshold: light graze resists opening; firm push opens smoothly.
        let yield_funnel = CorridorFunnelConfig {
            entry_yield_threshold: 0.50,
            ..Default::default()
        };
        assert_eq!(eval_entry_yield_gate(0.0, 0.50), 0.0);
        assert!(eval_entry_yield_gate(0.15, 0.50) < 0.05);
        assert!((eval_entry_yield_gate(0.50, 0.50) - 0.50).abs() < 1e-5);
        assert!((eval_entry_yield_gate(0.85, 0.50) - 1.0).abs() < 1e-5);

        // Very shallow graze (`depth = 0.004 m`, push_norm = 0.133 < 0.50): brush pushback & no entry_contact.
        input.probe_tip_world = Vec3::new(0.0, 0.004, 0.0);
        let graze = solve_corridor_contact_with_funnel(&input, &opts, Some(&yield_funnel), None);
        assert!(!graze.base.telemetry.entry_contact);
        assert!(
            graze.base.probe_position_correction_world.y < -1e-4,
            "light surface brush below entry_yield_threshold should emit gentle outward pushback: {:?}",
            graze.base.probe_position_correction_world
        );

        // Firm push (`depth = 0.035 m`, push_norm > 1.0 > 0.50): yields open cleanly with zero brush pushback!
        input.probe_tip_world = Vec3::new(0.0, 0.035, 0.0);
        let open = solve_corridor_contact_with_funnel(&input, &opts, Some(&yield_funnel), None);
        assert!(open.base.telemetry.entry_contact);
        assert!(open.base.telemetry.radial_strain > 0.5);
        assert!(open.base.probe_position_correction_world.y.abs() < 1e-6);

        // 5. SocketSpec -> CorridorFunnelConfig conversion.
        let mut sock = SocketSpec::default();
        assert!(CorridorFunnelConfig::from_socket_spec(&sock).is_none());
        sock.entry_radius_x_m = Some(0.015);
        sock.entry_radius_z_m = Some(0.028);
        sock.keep_out_normal_local = Some([0.0, 0.0, -1.0]);
        sock.keep_out_clearance_m = Some(0.020);
        sock.entry_yield_threshold = Some(0.30);
        let from_sock = CorridorFunnelConfig::from_socket_spec(&sock).expect("should build funnel");
        assert!(!from_sock.is_legacy_isotropic());
        assert!((from_sock.entry_radius_x_m - 0.015).abs() < 1e-6);
        assert!((from_sock.entry_radius_z_m - 0.028).abs() < 1e-6);
        assert_eq!(from_sock.keep_out_normal_local, Some([0.0, 0.0, -1.0]));
    }

    #[test]
    fn resolve_semantic_landmark_with_profile_resolves_custom_landmarks_and_falls_back() {
        use crate::body_profile::{
            parse_body_profile_toml, BodyProfileRegistry, BodyProfileSpec,
        };
        use backlot_bridge::{
            default_biped_bones, AnatomyIdentityKey, EntityHandle, SkeletonMetrics,
        };

        let profile_toml = r#"
[body]
id = "acme.custom-lm"
name = "Custom Landmarks"
version = "1.0.0"

[match]
ped_model_hashes = [777]

[custom_landmarks."pelvis.custom_entry"]
parent_bone = "SKEL_Pelvis"
offset_local_m = [0.0, -0.09, -0.03]
forward_local = [0.0, -1.0, 0.0]
up_local = [0.0, 0.0, 1.0]
default_opening_radii_m = [0.012, 0.026]
"#;
        let spec: BodyProfileSpec = parse_body_profile_toml(profile_toml).unwrap();
        let mut reg = BodyProfileRegistry::default();
        reg.register_author_profile(spec);
        let key = AnatomyIdentityKey {
            ped_model_hash: 777,
            ..Default::default()
        };
        let skel = SkeletonMetrics::preset_average();
        let profile = reg.resolve(key, skel, &[]);

        let root_rot = Quat::from_rotation_z(45.0_f32.to_radians());
        let root = TransformPod::from_glam(Vec3::new(2.0, -1.0, 0.0), root_rot);
        let bones = default_biped_bones(root, skel);
        let pelvis_tf = bones
            .iter()
            .find_map(|&(id, tf)| (id == SKEL_PELVIS).then_some(tf))
            .unwrap();
        let bone_count = bones.len() as u16;
        let actor = ActorSnapshot {
            handle: EntityHandle::new(5, 1),
            actor_seed: 5,
            archetype_hash: 0,
            root,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: skel,
            bone_slice: (0, bone_count),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: Default::default(),
            wearables: Default::default(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: key,
        };
        let world = WorldSnapshot {
            actors: vec![actor.clone()],
            bones,
            ..Default::default()
        };

        let fb_pos = Vec3::new(9.0, 9.0, 9.0);
        let fb_rot = Quat::IDENTITY;

        // 1. Custom profile landmark resolves onto rotated SKEL_Pelvis frame accurately.
        let custom = resolve_semantic_landmark_with_profile(
            &world,
            &actor,
            "pelvis.custom_entry",
            Some(&profile),
            fb_pos,
            fb_rot,
        );
        let expected_pos =
            pelvis_tf.position_vec3() + pelvis_tf.rotation_quat() * Vec3::new(0.0, -0.09, -0.03);
        let expected_outward = (pelvis_tf.rotation_quat() * Vec3::NEG_Y).normalize();
        let expected_inward = -expected_outward;
        assert!((custom.position_world - expected_pos).length() < 1e-5);
        assert!((custom.outward_normal_world - expected_outward).length() < 1e-5);
        assert!((custom.inward_axis_world - expected_inward).length() < 1e-5);
        assert!((custom.rotation_world * Vec3::Y - expected_inward).length() < 1e-5);

        // 2. Built-in landmark still resolves via fallback when not overridden in profile.
        let builtin = resolve_semantic_landmark_with_profile(
            &world,
            &actor,
            "pelvis.corridor_entry",
            Some(&profile),
            fb_pos,
            fb_rot,
        );
        let direct =
            resolve_semantic_landmark_world(&world, &actor, "pelvis.corridor_entry", fb_pos, fb_rot);
        assert_eq!(builtin, direct);

        // 3. Unknown landmark with no profile falls back cleanly to (fb_pos, fb_rot).
        let unknown = resolve_semantic_landmark_with_profile(
            &world,
            &actor,
            "unknown.landmark",
            None,
            fb_pos,
            fb_rot,
        );
        assert_eq!(unknown.position_world, fb_pos);
        assert_eq!(unknown.rotation_world, fb_rot);
    }

    #[test]
    fn cavity_radial_convergence_and_interior_coaxial_alignment_with_soft_firmness() {
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.024;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.065;
        input.corridor.max_cone_deg = 38.0;
        input.probe_yield = 1.0;
        input.corridor_yield = 0.0;
        input.dt = 1.0 / 60.0;

        // Probe enters cavity off-center by (15 mm, -24 mm) and tilted 35 deg inside 38 deg cone.
        let tilt = 35.0_f32.to_radians();
        let axis_tilted = Vec3::new(tilt.sin(), tilt.cos(), 0.0).normalize();
        input.probe_base_world = TransformPod::from_glam(Vec3::new(0.015, -0.15, -0.024), Quat::IDENTITY);
        input.probe_tip_world = Vec3::new(0.015, 0.020, -0.024);

        let opts = CorridorExtendedOptions {
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 38.0,
                hold_aim_angle_deg: 42.0,
                approach_angle_deg: Some(120.0),
            }),
            biomechanics: Some(CorridorBiomechanics {
                firmness: 0.25,
                friction: 0.30,
                responsiveness: 0.75,
            }),
            parent_scale: 1.0,
            probe_axis_world: Some(axis_tilted),
            ..Default::default()
        };

        let mut st = CorridorHysteresisState::default();
        let mut tip = input.probe_tip_world;
        let mut last_rot = Quat::IDENTITY;
        for _ in 0..30 {
            input.probe_tip_world = tip;
            let out = solve_corridor_contact_with_funnel(&input, &opts, None, Some(&mut st));
            tip += out.base.probe_position_correction_world;
            last_rot = out.base.probe_target_rot_world;
        }
        let radial_err_mm = tip.x.hypot(tip.z) * 1000.0;
        assert!(
            radial_err_mm < 2.0,
            "interior radial centering with softness=0.25 must converge < 2 mm, got {radial_err_mm:.2} mm"
        );
        let final_axis = (last_rot * axis_tilted).normalize();
        let residual_deg = final_axis.dot(Vec3::Y).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            residual_deg < 12.0,
            "interior coaxial steering must reduce 35 deg tilt below 12 deg, got {residual_deg:.2} deg"
        );
    }

    #[test]
    fn tapered_probe_sampling_shoulder_stop_depth_and_entry_rim_clamping() {
        let radii = [0.010_f32, 0.014, 0.034, 0.034];
        let len = 0.218_f32;

        // 1. Piecewise-linear station sampling & edge cases.
        assert_eq!(sample_tapered_probe_radius_at_station(&[], len, 0.05), None);
        assert_eq!(sample_tapered_probe_radius_at_station(&[0.018], len, 0.05), Some(0.018));
        assert_eq!(sample_tapered_probe_radius_at_station(&radii, 0.0, 0.05), None);
        assert!((sample_tapered_probe_radius_at_station(&radii, len, -0.02).unwrap() - 0.010).abs() < 1e-6);
        assert!((sample_tapered_probe_radius_at_station(&radii, len, 0.0).unwrap() - 0.010).abs() < 1e-6);
        let s1 = len / 3.0;
        let s2 = 2.0 * len / 3.0;
        assert!((sample_tapered_probe_radius_at_station(&radii, len, s1).unwrap() - 0.014).abs() < 1e-6);
        assert!((sample_tapered_probe_radius_at_station(&radii, len, s2).unwrap() - 0.034).abs() < 1e-6);
        assert!((sample_tapered_probe_radius_at_station(&radii, len, 0.50).unwrap() - 0.034).abs() < 1e-6);

        // 2. Exact linear shoulder-stop crossing (`0.014 -> 0.034` crossing `0.026` at frac = 0.6).
        let stop = compute_tapered_shoulder_stop_depth(&radii, len, 0.026)
            .expect("bottle shoulder must cross 26 mm limit");
        let expected_stop = s1 + 0.6 * (s2 - s1);
        assert!(
            (stop - expected_stop).abs() < 1e-5,
            "expected exact linear stop depth {expected_stop:.6}, got {stop:.6}"
        );
        assert!((sample_tapered_probe_radius_at_station(&radii, len, stop).unwrap() - 0.026).abs() < 1e-5);

        // Tip already wider -> Some(0.0); never exceeds -> None.
        assert_eq!(compute_tapered_shoulder_stop_depth(&radii, len, 0.008), Some(0.0));
        assert_eq!(compute_tapered_shoulder_stop_depth(&radii, len, 0.040), None);
        assert_eq!(compute_tapered_shoulder_stop_depth(&[0.010, 0.026, 0.026], len, 0.026), None);
        assert!(compute_tapered_shoulder_stop_depth(&[0.010, 0.026, 0.034], len, 0.026).is_some());

        // 3. `solve_corridor_contact_tapered`: fallback when `taper` is None/empty.
        let mut input = base_input();
        input.corridor.entry_radius_m = 0.020;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.160;
        input.probe_radius_m = 0.015;
        input.probe_tip_world = Vec3::new(0.0, 0.04, 0.0);
        let opts = CorridorExtendedOptions {
            parent_scale: 1.0,
            ..Default::default()
        };
        let no_taper = solve_corridor_contact_tapered(&input, &opts, None, None, None);
        assert!((no_taper.rim_radius_at_entry_m - 0.015).abs() < 1e-6);
        assert!(!no_taper.shoulder_stop_engaged);
        assert!((no_taper.effective_max_depth_m - 0.160).abs() < 1e-6);

        // 4. Oral corridor (`entry_radius = 0.020`, `max_safe_dilation = 0.026`) admits narrow tip/neck
        //    cleanly (`0.010 -> 0.014 -> ~0.026 m`) and engages hard shoulder-stop before 34 mm barrel!
        let taper_spec = TaperedProbeSpec {
            segment_radii_tip_to_base_m: &radii,
            probe_length_m: len,
            max_safe_dilation_m: Some(0.026),
        };
        input.probe_tip_world = Vec3::new(0.0, 0.0, 0.0);
        let at_tip = solve_corridor_contact_tapered(&input, &opts, Some(&taper_spec), None, None);
        assert!((at_tip.rim_radius_at_entry_m - 0.010).abs() < 1e-5);
        assert!(!at_tip.shoulder_stop_engaged);

        input.probe_tip_world = Vec3::new(0.0, s1, 0.0);
        let at_neck = solve_corridor_contact_tapered(&input, &opts, Some(&taper_spec), None, None);
        assert!((at_neck.rim_radius_at_entry_m - 0.014).abs() < 1e-5);
        assert!(!at_neck.shoulder_stop_engaged);
        assert!(at_neck.base.base.probe_position_correction_world.y.abs() < 1e-6);

        // Push past shoulder stop (`depth = 0.15 > stop`): clamped to `stop`, engaged == true,
        // rim_radius_at_entry_m <= 0.026 (never dilates to 34 mm barrel!).
        input.probe_tip_world = Vec3::new(0.0, 0.150, 0.0);
        let at_barrel = solve_corridor_contact_tapered(&input, &opts, Some(&taper_spec), None, None);
        assert!(at_barrel.shoulder_stop_engaged);
        assert!((at_barrel.effective_max_depth_m - stop).abs() < 1e-5);
        assert!(at_barrel.base.base.clamped_depth_m <= stop + 1e-6);
        assert!((at_barrel.rim_radius_at_entry_m - 0.026).abs() < 1e-5);
        assert!(at_barrel.base.base.probe_position_correction_world.y < -0.02);

        // 5. Default max_safe fallback (`entry_radius * 1.45 = 0.029`) also stops before 34 mm barrel.
        let default_safe_spec = TaperedProbeSpec {
            segment_radii_tip_to_base_m: &radii,
            probe_length_m: len,
            max_safe_dilation_m: None,
        };
        let at_default_stop =
            solve_corridor_contact_tapered(&input, &opts, Some(&default_safe_spec), None, None);
        assert!(at_default_stop.shoulder_stop_engaged);
        assert!((at_default_stop.rim_radius_at_entry_m - 0.029).abs() < 1e-4);
    }

    #[test]
    fn curved_90_deg_pre_resolved_waypoints_preserve_monotonic_arc_length() {
        let wps = vec![
            DepthWaypoint {
                bone: None,
                depth_m: 0.04,
                offset_local: [0.0, 0.04, 0.0],
                radius_m: None,
                tangent_local: Some([0.0, 1.0, 0.0]),
                corner_smoothing: Some(1.0),
                pre_resolved_corridor_local: true,
            },
            DepthWaypoint {
                bone: None,
                depth_m: 0.08,
                offset_local: [0.035, 0.065, 0.0],
                radius_m: None,
                tangent_local: Some([
                    std::f32::consts::FRAC_1_SQRT_2,
                    std::f32::consts::FRAC_1_SQRT_2,
                    0.0,
                ]),
                corner_smoothing: Some(1.0),
                pre_resolved_corridor_local: true,
            },
            DepthWaypoint {
                bone: None,
                // Sharp >=90 deg bend where raw `y` decreases while true spline arc length increases!
                depth_m: 0.05,
                offset_local: [0.075, 0.050, 0.0],
                radius_m: None,
                tangent_local: Some([1.0, -0.35, 0.0]),
                corner_smoothing: Some(1.0),
                pre_resolved_corridor_local: true,
            },
        ];

        let knots = build_corridor_knots(&wps, 0.16);
        assert_eq!(knots.len(), 4);
        for pair in knots.windows(2) {
            assert!(
                pair[1].0 > pair[0].0,
                "knots must keep strict monotonic arc length s: {:?} -> {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        // Final knot must stay near x = 0.075 rather than being sorted ahead of knot 2.
        assert!((knots.last().unwrap().1.x - 0.075).abs() < 1e-5);
        let total_s = knots.last().unwrap().0;
        let (p_mid, t_mid) = eval_corridor_knots_at_depth(&knots, total_s * 0.55);
        assert!(p_mid.x > 0.01 && t_mid.is_finite() && t_mid.length() > 0.99);
    }

    #[test]
    fn wave3_spline_following_and_radial_capture_hysteresis_states() {
        let curved_wps = vec![
            DepthWaypoint {
                bone: None,
                depth_m: 0.06,
                offset_local: [0.0, 0.0, 0.025],
                radius_m: None,
                tangent_local: Some([0.0, 0.92, 0.39]),
                corner_smoothing: Some(1.0),
                pre_resolved_corridor_local: false,
            },
            DepthWaypoint {
                bone: None,
                depth_m: 0.12,
                offset_local: [0.0, 0.0, 0.055],
                radius_m: None,
                tangent_local: Some([0.0, 0.85, 0.52]),
                corner_smoothing: Some(1.0),
                pre_resolved_corridor_local: false,
            },
        ];
        let corridor = CorridorGeometry {
            entry_radius_m: 0.025,
            min_depth_m: 0.0,
            max_depth_m: 0.14,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 25.0,
        };
        let opts = CorridorExtendedOptions {
            waypoints: &curved_wps,
            cone_hysteresis: None,
            hand_grip: None,
            biomechanics: None,
            parent_scale: 1.0,
            probe_axis_world: None,
            probe_segment_radii_m: &[],
            corridor_sdf: None,
        };
        // Straight-line probe at y=0.10, z=0.0 must be pulled UP (+Z) toward the curved spline centerline!
        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.05, 0.0), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, 0.10, 0.0),
            probe_radius_m: 0.02,
            chain: None,
            prev_depth_m: Some(0.08),
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let curved_out = solve_corridor_contact_extended(&input, &opts, None);
        assert!(
            curved_out.base.probe_position_correction_world.z > 0.02,
            "curved waypoint corridor must pull probe onto elevated +Z spline centerline, got {:?}",
            curved_out.base.probe_position_correction_world
        );

        // Explicit radial_capture_radius_m gates Missed -> Engaged -> Disengaged hysteresis.
        let funnel = CorridorFunnelConfig {
            radial_capture_radius_m: 0.06,
            ..CorridorFunnelConfig::default()
        };
        let mut hyst = CorridorHysteresisState::default();
        let straight_opts = CorridorExtendedOptions {
            parent_scale: 1.0,
            ..CorridorExtendedOptions::default()
        };
        // 1) Outside radial capture radius (0.12 m > 0.06 m) -> Missed, zero pull!
        let mut cap_in = input.clone();
        cap_in.probe_tip_world = Vec3::new(0.12, 0.03, 0.0);
        let out_miss = solve_corridor_contact_with_funnel(
            &cap_in,
            &straight_opts,
            Some(&funnel),
            Some(&mut hyst),
        );
        assert_eq!(out_miss.base.telemetry.capture_state, CorridorCaptureState::Missed);
        assert!(!out_miss.base.telemetry.entry_contact);
        assert_eq!(out_miss.approach_weight, 0.0);
        assert!(out_miss.base.probe_position_correction_world.length() < 1e-6);

        // 2) Inside capture radius & entry cross-section -> Engaged!
        cap_in.probe_tip_world = Vec3::new(0.01, 0.03, 0.0);
        let out_eng = solve_corridor_contact_with_funnel(
            &cap_in,
            &straight_opts,
            Some(&funnel),
            Some(&mut hyst),
        );
        assert_eq!(out_eng.base.telemetry.capture_state, CorridorCaptureState::Engaged);
        assert!(out_eng.base.telemetry.entry_contact);

        // 3) Pull radially outside disengage threshold (0.06 * 1.35 = 0.081 m) -> Disengaged!
        cap_in.probe_tip_world = Vec3::new(0.10, 0.03, 0.0);
        let out_dis = solve_corridor_contact_with_funnel(
            &cap_in,
            &straight_opts,
            Some(&funnel),
            Some(&mut hyst),
        );
        assert_eq!(
            out_dis.base.telemetry.capture_state,
            CorridorCaptureState::Disengaged
        );
        assert!(!out_dis.base.telemetry.entry_contact);
    }

    #[test]
    fn kinematics_target_decouples_curved_centerline_and_coaxial_rot_from_xpbd_and_deadzones() {
        let bio = CorridorBiomechanics {
            firmness: 0.08, // Very soft tissue -> small XPBD k; must NOT soften KinematicsTarget!
            ..CorridorBiomechanics::default()
        };

        let corridor = CorridorGeometry {
            entry_radius_m: 0.040,
            min_depth_m: 0.0,
            max_depth_m: 0.160,
            curve_bend_deg: [28.0, 0.0],
            max_cone_deg: 35.0,
        };
        let depth_m = 0.080;
        let has_bend = true;
        let (c_exact, t_exact) = eval_corridor_centerline_at_depth(
            &[],
            corridor.curve_bend_deg,
            corridor.max_depth_m,
            depth_m,
            1.0,
            has_bend,
        );

        // 1. Thick probe (r >= 0.85 * corridor_r) inside curve with small 3 deg axis tilt:
        //    zero radial play, zero XPBD attenuation, zero 5-deg coaxial deadzone!
        let tilted_3 = Quat::from_rotation_x(3.0_f32.to_radians());
        let thick_in = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(c_exact - t_exact * 0.12, tilted_3),
            probe_tip_world: c_exact + Vec3::new(0.015, 0.0, 0.008),
            probe_radius_m: 0.036,
            chain: None,
            prev_depth_m: Some(depth_m),
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let thick_opts = CorridorExtendedOptions {
            biomechanics: Some(bio),
            probe_axis_world: Some((tilted_3 * Vec3::Y).normalize()),
            ..CorridorExtendedOptions::default()
        };
        let thick_out = solve_corridor_contact_extended(&thick_in, &thick_opts, None);
        let kt = thick_out.base.kinematics_target;
        assert!(kt.is_engaged);
        assert!(
            (kt.kinematic_weight - 1.0).abs() < 1e-4,
            "inside capture must keep kinematic_weight=1.0, got {}",
            kt.kinematic_weight
        );
        // Thick probe locks directly onto exact curved centerline point C(s) regardless of soft XPBD k.
        let tip_err = (kt.centerline_world - c_exact).length();
        assert!(
            tip_err < 0.012,
            "thick probe KinematicsTarget must track curved centerline without XPBD attenuation (err={tip_err:.4} m)"
        );
        let aligned_axis = ((kt.target_rot_world * tilted_3.inverse()) * (tilted_3 * Vec3::Y)).normalize();
        let axis_err_deg = aligned_axis.dot(kt.tangent_world).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            axis_err_deg < 0.25,
            "zero 5-deg coaxial deadzone inside capture: 3 deg error must align cleanly, got {axis_err_deg:.3} deg"
        );

        // 2. Thin probe (r < 0.85 * corridor_r): allows bounded radial play <= (r_c - r_p) * 0.5.
        let thin_in = CorridorSolveInput {
            probe_radius_m: 0.010,
            probe_tip_world: c_exact + Vec3::new(0.028, 0.0, 0.0),
            ..thick_in.clone()
        };
        let thin_out = solve_corridor_contact_extended(&thin_in, &thick_opts, None);
        let kt_thin = thin_out.base.kinematics_target;
        let play_max = (0.040 - 0.010) * 0.5;
        let proj = (kt_thin.centerline_world - c_exact).dot(kt_thin.tangent_world);
        let radial_play = ((kt_thin.centerline_world - c_exact) - kt_thin.tangent_world * proj).length();
        assert!(
            radial_play > 0.005 && radial_play <= play_max + 1e-4,
            "thin probe must retain bounded radial play in (0, {play_max:.4}], got {radial_play:.4}"
        );

        // 3. Pre-entry (depth_m < 0 within funnel): smooth C^1 Hermite lead-in toward (C(0), T(0)).
        let pre_in = CorridorSolveInput {
            probe_base_world: TransformPod::from_glam(Vec3::new(0.04, -0.20, 0.02), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.04, -0.06, 0.02),
            prev_depth_m: None,
            ..thick_in
        };
        let pre_opts = CorridorExtendedOptions {
            probe_axis_world: Some(Vec3::Y),
            ..CorridorExtendedOptions::default()
        };
        let pre_out = solve_corridor_contact_extended(&pre_in, &pre_opts, None);
        let kt_pre = pre_out.base.kinematics_target;
        assert!(!kt_pre.is_engaged && kt_pre.kinematic_weight > 0.1);
        assert!(
            kt_pre.centerline_world.length() < pre_in.probe_tip_world.length(),
            "Hermite pre-entry lead-in must guide smoothly from probe tip toward C(0)"
        );
    }

    #[test]
    fn engaged_coaxial_alignment_smoothly_aligns_steep_tilted_head_beyond_aim_angle() {
        // Reproduces a kneeling partner tilted back +35° while an open-loop `.bclip` approaches
        // at +20° up (55° total angle > `aim_angle_deg = 38°`, <= 85°): `cone_locked` preserves
        // hysteresis (`false`), while `kinematics_target.target_rot_world` still aligns coaxially
        // into the corridor once engaged (`depth_m >= 0`) and ramps C^1 smoothly on approach.
        let corridor = CorridorGeometry {
            entry_radius_m: 0.024,
            min_depth_m: 0.0,
            max_depth_m: 0.065,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 38.0,
        };
        let tilted_55 = Quat::from_rotation_x(55.0_f32.to_radians());
        let mut hyst = CorridorHysteresisState::default();
        let opts = CorridorExtendedOptions {
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 38.0,
                hold_aim_angle_deg: 42.0,
                approach_angle_deg: Some(120.0),
            }),
            probe_axis_world: Some((tilted_55 * Vec3::Y).normalize()),
            ..CorridorExtendedOptions::default()
        };
        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor,
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.14, -0.05), tilted_55),
            probe_tip_world: Vec3::new(0.0, 0.020, 0.0),
            probe_radius_m: 0.012,
            chain: None,
            prev_depth_m: Some(0.015),
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let out = solve_corridor_contact_extended(&input, &opts, Some(&mut hyst));
        assert!(!out.cone_locked, "55 deg > aim 38 deg must preserve cone_locked == false");
        let kt = out.base.kinematics_target;
        assert!(kt.is_engaged);
        let aligned_axis = ((kt.target_rot_world * tilted_55.inverse()) * (tilted_55 * Vec3::Y)).normalize();
        let err_deg = aligned_axis.dot(Vec3::Y).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(
            err_deg <= 18.5,
            "engaged corridor probe within 85 deg must pull into comfort margin (<= 18 deg), got {err_deg:.2} deg"
        );
    }

    /// Sweep the authored tip along the corridor axis through the entry plane at a fixed radial
    /// offset and return `(authored_depth_mm, kinematic_target_corridor_local_mm)` per step.
    /// The corridor frame is deliberately rotated and translated so frame handling is exercised.
    fn sweep_kinematic_target_local_mm(
        corridor: &CorridorGeometry,
        probe_radius_m: f32,
        probe_segment_radii_m: &[f32],
        radial_offset_m: [f32; 2],
        step_mm: f32,
        half_range_mm: f32,
        sdf: Option<(&crate::local_sdf::LocalSdfGrid, TransformPod)>,
    ) -> Vec<(f32, Vec3)> {
        let corridor_pos = Vec3::new(0.30, -0.20, 1.40);
        let corridor_rot =
            Quat::from_euler(glam::EulerRot::XYZ, 0.40, -0.30, 0.70).normalize();
        let (corridor_pos, corridor_rot) = if sdf.is_some() {
            (Vec3::ZERO, Quat::IDENTITY)
        } else {
            (corridor_pos, corridor_rot)
        };
        let opts = CorridorExtendedOptions {
            probe_segment_radii_m,
            corridor_sdf: sdf,
            ..CorridorExtendedOptions::default()
        };
        let steps = (half_range_mm / step_mm).round() as i32;
        let mut out = Vec::with_capacity((2 * steps + 1) as usize);
        for i in -steps..=steps {
            let depth_mm = i as f32 * step_mm;
            let tip_local =
                Vec3::new(radial_offset_m[0], depth_mm * 0.001, radial_offset_m[1]);
            let tip_world = corridor_pos + corridor_rot * tip_local;
            let input = CorridorSolveInput {
                corridor_world: TransformPod::from_glam(corridor_pos, corridor_rot),
                corridor: corridor.clone(),
                probe_base_world: TransformPod::from_glam(
                    tip_world - corridor_rot * Vec3::Y * 0.15,
                    corridor_rot,
                ),
                probe_tip_world: tip_world,
                probe_radius_m,
                chain: None,
                prev_depth_m: None,
                dt: 1.0 / 60.0,
                probe_yield: 1.0,
                corridor_yield: 0.0,
            };
            let kt = solve_corridor_contact_extended(&input, &opts, None)
                .base
                .kinematics_target;
            assert!(
                kt.kinematic_weight > 0.5,
                "sweep must stay inside the capture funnel (depth {depth_mm} mm, w={})",
                kt.kinematic_weight
            );
            let local_mm = corridor_rot.inverse() * (kt.centerline_world - corridor_pos) * 1000.0;
            out.push((depth_mm, local_mm));
        }
        out
    }

    /// Bound the per-step change of the swept target (value) and of its finite difference
    /// (slope). `skip_slope_near_mm` excludes one known, intentional hard corner from the slope
    /// check only (the value check always covers the whole sweep).
    fn assert_sweep_value_and_slope_continuous(
        label: &str,
        samples: &[(f32, Vec3)],
        max_step_mm: f32,
        max_slope_change_mm: f32,
        skip_slope_near_mm: Option<(f32, f32)>,
    ) {
        let mut prev_delta: Option<Vec3> = None;
        for w in samples.windows(2) {
            let (d0, p0) = w[0];
            let (d1, p1) = w[1];
            let delta = p1 - p0;
            assert!(
                delta.length() <= max_step_mm,
                "{label}: target moved {:.3} mm in one step ({d0:.2} -> {d1:.2} mm authored depth), limit {max_step_mm} mm; {p0:?} -> {p1:?}",
                delta.length()
            );
            let skip = skip_slope_near_mm
                .is_some_and(|(centre, half_width)| (d0 - centre).abs() <= half_width);
            if let Some(pd) = prev_delta {
                if !skip {
                    assert!(
                        (delta - pd).length() <= max_slope_change_mm,
                        "{label}: target step changed by {:.3} mm between consecutive steps at {d0:.2} mm authored depth, limit {max_slope_change_mm} mm; {pd:?} -> {delta:?}",
                        (delta - pd).length()
                    );
                }
            }
            prev_delta = Some(delta);
        }
    }

    #[test]
    fn kinematics_target_is_value_and_slope_continuous_through_the_entry_plane() {
        const STEP_MM: f32 = 0.25;
        const RANGE_MM: f32 = 30.0;
        let plain = |entry_radius_m: f32| CorridorGeometry {
            entry_radius_m,
            min_depth_m: 0.0,
            max_depth_m: 0.120,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 35.0,
        };

        // (label, corridor radius, probe radius, raw radial offset of the authored tip)
        //  - slim probe, tip inside the radial play: engaged target keeps the raw offset
        //  - slim probe, tip beyond the radial play: engaged target sits on the play limit
        //  - thick probe (>= 0.85 of the corridor radius): engaged target is the exact centerline
        let plain_cases = [
            ("slim probe inside play", 0.020_f32, 0.005_f32, [0.006_f32, 0.003_f32]),
            ("slim probe beyond play", 0.020, 0.005, [0.012, -0.006]),
            ("thick probe", 0.020, 0.018, [0.006, 0.003]),
        ];
        for (label, corridor_r, probe_r, offset) in plain_cases {
            let samples = sweep_kinematic_target_local_mm(
                &plain(corridor_r),
                probe_r,
                &[],
                offset,
                STEP_MM,
                RANGE_MM,
                None,
            );
            assert_sweep_value_and_slope_continuous(label, &samples, 0.30, 0.02, None);
            // No axial lead, stall or suction: with `min_depth_m = 0` the target's axial
            // coordinate is the authored depth on both sides of the plane.
            for &(depth_mm, p) in &samples {
                assert!(
                    (p.y - depth_mm).abs() < 0.02,
                    "{label}: target axial {:.3} mm must follow authored depth {depth_mm:.2} mm",
                    p.y
                );
            }
            // Both branches agree on the radial position at the plane: bounded play for a slim
            // probe, exact centerline for a thick one.
            let play_mm = if probe_r >= corridor_r * 0.85 {
                0.0
            } else {
                (corridor_r - probe_r) * 0.5 * 1000.0
            };
            let raw_mm = Vec3::new(offset[0], 0.0, offset[1]).length() * 1000.0;
            let expect_mm = raw_mm.min(play_mm);
            for &(depth_mm, p) in samples.iter().filter(|(d, _)| d.abs() <= 0.5) {
                let radial_mm = Vec3::new(p.x, 0.0, p.z).length();
                assert!(
                    (radial_mm - expect_mm).abs() < 0.05,
                    "{label}: radial offset at {depth_mm:.2} mm must be {expect_mm:.3} mm on both sides of the entry plane, got {radial_mm:.3} mm"
                );
            }
        }

        // Socket with `min_depth_m > 0` (the showcase body profiles use 12-15 mm): the floor
        // fades in past the plane instead of stepping the target 15 mm in one tick. The only
        // remaining corner is the clamp release at `depth == min_depth` (target at rest, then
        // following the authored motion again), which is not at the entry plane.
        let floored = CorridorGeometry {
            entry_radius_m: 0.021,
            min_depth_m: 0.015,
            max_depth_m: 0.120,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 35.0,
        };
        let samples = sweep_kinematic_target_local_mm(
            &floored,
            0.008,
            &[],
            [0.005, 0.002],
            STEP_MM,
            RANGE_MM,
            None,
        );
        assert_sweep_value_and_slope_continuous(
            "min_depth socket",
            &samples,
            0.80,
            0.13,
            Some((15.0, 0.5)),
        );
        for &(depth_mm, p) in &samples {
            if depth_mm <= 0.0 {
                assert!(
                    (p.y - depth_mm).abs() < 0.02,
                    "min_depth socket: pre-entry axial {:.3} mm must follow authored depth {depth_mm:.2} mm",
                    p.y
                );
            } else {
                assert!(
                    p.y >= depth_mm - 0.02 && p.y <= depth_mm.max(15.0) + 0.02,
                    "min_depth socket: engaged axial {:.3} mm must lie between authored depth {depth_mm:.2} mm and the 15 mm floor",
                    p.y
                );
            }
            if depth_mm >= 15.0 {
                assert!((p.y - depth_mm).abs() < 0.02);
            }
        }
        let at_10mm = samples
            .iter()
            .find(|(d, _)| (*d - 10.0).abs() < 1e-3)
            .expect("10 mm sample")
            .1;
        assert!(
            (at_10mm.y - 15.0).abs() < 0.05,
            "min_depth floor must be fully in effect once the fade has completed, got {:.3} mm",
            at_10mm.y
        );

        // Same floor with a depth-varying probe radius (base -> tip): the radial play must not
        // step at the plane when the telemetry station jumps from the tip to `min_depth`.
        let samples = sweep_kinematic_target_local_mm(
            &CorridorGeometry {
                entry_radius_m: 0.020,
                ..floored
            },
            0.006,
            &[0.011, 0.009, 0.006],
            [0.012, -0.006],
            STEP_MM,
            RANGE_MM,
            None,
        );
        assert_sweep_value_and_slope_continuous(
            "min_depth socket with tapered probe",
            &samples,
            0.80,
            0.13,
            Some((15.0, 0.5)),
        );
    }

    /// Fraction of the probe-axis -> corridor-axis arc applied to the kinematic target rotation.
    fn kinematic_rotation_weight(angle_deg: f32, depth_m: f32) -> f32 {
        let tilt = Quat::from_rotation_x(angle_deg.to_radians());
        let opts = CorridorExtendedOptions {
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 38.0,
                hold_aim_angle_deg: 42.0,
                approach_angle_deg: Some(120.0),
            }),
            probe_axis_world: Some((tilt * Vec3::Y).normalize()),
            ..CorridorExtendedOptions::default()
        };
        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: CorridorGeometry {
                entry_radius_m: 0.024,
                min_depth_m: 0.0,
                max_depth_m: 0.065,
                curve_bend_deg: [0.0, 0.0],
                max_cone_deg: 38.0,
            },
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.14, 0.0), tilt),
            probe_tip_world: Vec3::new(0.0, depth_m, 0.0),
            probe_radius_m: 0.012,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let kt = solve_corridor_contact_extended(&input, &opts, None)
            .base
            .kinematics_target;
        let mut delta = (kt.target_rot_world * tilt.inverse()).normalize();
        if delta.w < 0.0 {
            delta = -delta;
        }
        let applied_deg = (2.0 * delta.xyz().length().atan2(delta.w)).to_degrees();
        applied_deg / angle_deg
    }

    #[test]
    fn kinematic_alignment_weight_has_no_cliff_across_probe_axis_angles() {
        const STEP_DEG: f32 = 0.25;
        // Largest tolerated change of the rotation weight per degree of probe-axis angle. The
        // old hard gate dropped the weight by ~0.81 between 85.0 and 85.01 degrees.
        const MAX_WEIGHT_CHANGE_PER_DEG: f32 = 0.08;
        for (label, depth_m) in [("engaged", 0.020_f32), ("pre-entry", -0.010_f32)] {
            let mut prev: Option<(f32, f32)> = None;
            let mut w_at_85 = f32::NAN;
            let mut w_at_120 = f32::NAN;
            for i in 4..=480 {
                let angle_deg = i as f32 * STEP_DEG;
                let w = kinematic_rotation_weight(angle_deg, depth_m);
                assert!(
                    w.is_finite() && (-1e-3..=1.0 + 1e-3).contains(&w),
                    "{label}: rotation weight {w} out of range at {angle_deg} deg"
                );
                if let Some((prev_angle, prev_w)) = prev {
                    assert!(
                        (w - prev_w).abs() <= MAX_WEIGHT_CHANGE_PER_DEG * STEP_DEG,
                        "{label}: rotation weight jumped {prev_w:.3} -> {w:.3} between {prev_angle:.2} and {angle_deg:.2} deg"
                    );
                    if angle_deg > 55.0 {
                        assert!(
                            w <= prev_w + 1e-3,
                            "{label}: rotation weight must not rise again past the comfort margin ({prev_w:.3} -> {w:.3} at {angle_deg:.2} deg)"
                        );
                    }
                }
                if (angle_deg - 85.0).abs() < 1e-3 {
                    w_at_85 = w;
                }
                if (angle_deg - 120.0).abs() < 1e-3 {
                    w_at_120 = w;
                }
                prev = Some((angle_deg, w));
            }
            // Behaviour up to 85 degrees is unchanged (16 degree comfort margin at 85), and the
            // pull has fully released well before the probe points backwards.
            assert!(
                w_at_85 > 0.75 && w_at_85 < 0.85,
                "{label}: weight at 85 deg must stay ~(85-16)/85, got {w_at_85:.3}"
            );
            assert!(
                w_at_120.abs() < 1e-3,
                "{label}: weight must have faded to zero by 120 deg, got {w_at_120:.3}"
            );
        }
    }

    /// Straight synthetic cavity: open lumen of `lumen_radius_m` around the grid-local `+Y`
    /// axis (positive inside the lumen, negative in tissue), 1 mm voxels.
    fn straight_lumen_grid(lumen_radius_m: f32) -> crate::local_sdf::LocalSdfGrid {
        crate::local_sdf::LocalSdfGrid::bake_from_fn(
            [32, 32, 32],
            1.0,
            [-0.0155, -0.004, -0.0155],
            0,
            |p| lumen_radius_m - p.x.hypot(p.z),
        )
        .expect("bake straight lumen grid")
    }

    #[test]
    fn bsdf_wall_push_keeps_probe_surface_inside_lumen_for_tips_offset_toward_either_wall() {
        const LUMEN_R: f32 = 0.006;
        const DEPTH: f32 = 0.015;
        // One voxel of `.bsdf` quantisation slack.
        const TOL: f32 = 0.00075;
        let grid = straight_lumen_grid(LUMEN_R);
        // Authored corridor is wider than the real lumen, so the play-limited target would rub
        // the wall without the grid.
        let corridor = CorridorGeometry {
            entry_radius_m: 0.012,
            min_depth_m: 0.0,
            max_depth_m: 0.025,
            curve_bend_deg: [0.0, 0.0],
            max_cone_deg: 35.0,
        };
        let solve = |probe_r: f32, tip_offset: Vec3, with_grid: bool| {
            let tip = Vec3::new(0.0, DEPTH, 0.0) + tip_offset;
            let input = CorridorSolveInput {
                corridor_world: TransformPod::IDENTITY,
                corridor: corridor.clone(),
                probe_base_world: TransformPod::from_glam(tip - Vec3::Y * 0.15, Quat::IDENTITY),
                probe_tip_world: tip,
                probe_radius_m: probe_r,
                chain: None,
                prev_depth_m: Some(DEPTH),
                dt: 1.0 / 60.0,
                probe_yield: 1.0,
                corridor_yield: 0.0,
            };
            let opts = CorridorExtendedOptions {
                corridor_sdf: with_grid.then_some((&grid, TransformPod::IDENTITY)),
                ..CorridorExtendedOptions::default()
            };
            solve_corridor_contact_extended(&input, &opts, None)
        };

        // Slim probe (4 mm in a 6 mm lumen), authored tip 14 mm off-axis: 8 mm inside tissue.
        let probe_r = 0.004_f32;
        let play_max = (corridor.entry_radius_m - probe_r) * 0.5;
        for dir in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let tip_offset = dir * 0.014;
            let without = solve(probe_r, tip_offset, false).base.kinematics_target;
            let with = solve(probe_r, tip_offset, true);
            assert!(with.sdf_sampled);
            assert!(
                with.sdf_clearance_m.is_some_and(|c| c < 0.0),
                "authored tip is inside tissue, telemetry must say so: {:?}",
                with.sdf_clearance_m
            );
            let kt = with.base.kinematics_target;
            assert!(kt.is_engaged);
            let radial = Vec3::new(kt.centerline_world.x, 0.0, kt.centerline_world.z);
            let radial_without =
                Vec3::new(without.centerline_world.x, 0.0, without.centerline_world.z);
            assert!(
                (radial_without.length() - play_max).abs() < 1e-4,
                "control without a grid sits on the play limit, got {radial_without:?}"
            );
            assert!(
                radial.length() + probe_r <= LUMEN_R + TOL,
                "tip toward {dir:?}: probe surface must stay inside the {LUMEN_R} m lumen, target offset {:.4} m + radius {probe_r} m",
                radial.length()
            );
            assert!(
                radial.length() < radial_without.length() - 0.001,
                "tip toward {dir:?}: the grid must pull the target off the wall ({:.4} m -> {:.4} m)",
                radial_without.length(),
                radial.length()
            );
            assert!(
                radial.dot(dir) > -1e-4,
                "tip toward {dir:?}: push must never carry the target across the centerline, got {radial:?}"
            );
            assert!(
                (kt.centerline_world.y - DEPTH).abs() < 1e-4,
                "wall push is radial only, axial moved to {}",
                kt.centerline_world.y
            );
        }

        // Probe wider than the lumen (7 mm in 6 mm): the best the target can do is the
        // centerline; it must not be pushed through it into the far wall.
        let wide_r = 0.007_f32;
        for dir in [Vec3::X, -Vec3::X] {
            let kt = solve(wide_r, dir * 0.014, true).base.kinematics_target;
            let radial = Vec3::new(kt.centerline_world.x, 0.0, kt.centerline_world.z);
            assert!(
                radial.length() < 0.0005 && radial.dot(dir) > -0.0005,
                "oversize probe toward {dir:?} must settle on the centerline, got {radial:?}"
            );
        }

        // The push fades in past the entry plane rather than switching on at depth 0.
        let samples = sweep_kinematic_target_local_mm(
            &corridor,
            probe_r,
            &[],
            [0.014, 0.0],
            0.25,
            3.5,
            Some((&grid, TransformPod::IDENTITY)),
        );
        assert_sweep_value_and_slope_continuous(
            "bsdf push at entry",
            &samples,
            0.35,
            0.05,
            None,
        );
    }
}
