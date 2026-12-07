use backlot_bridge::{
    bones::{
        SKEL_HEAD, SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_THIGH, SKEL_L_UPPER_ARM,
        SKEL_NECK_1, SKEL_PELVIS, SKEL_ROOT, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_FOREARM,
        SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
    },
    limb_chain_bone_ids, solve_fk_world_bones_layered, BonePoseOverride, EntityHandle, LimbSlot,
    SkeletonMetrics, TransformPod,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    ik::{
        solve_bone_space_ik_with_pole, solve_multi_chain_ik, BoneSpaceIkInput, EffectorTarget,
        MultiChainIkConfig,
    },
    manifest::PostureState,
};

/// Diagnostic record for an active Two-Bone IK pin evaluated on an [`ActorRigPose`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluatedIkPin {
    pub limb: LimbSlot,
    pub target_world: [f32; 3],
    pub pole_world: [f32; 3],
    pub weight: f32,
    pub error_mm: f32,
    pub bend_angle_deg: f32,
    pub hyperextension_clamped: bool,
    pub pole_flip_detected: bool,
}

/// Complete 3D evaluated rig pose for a single actor at a simulation tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActorRigPose {
    pub role: String,
    pub actor: EntityHandle,
    pub root: TransformPod,
    pub posture: PostureState,
    pub bones: Vec<(u16, TransformPod)>,
    pub ik_pins_applied: Vec<EvaluatedIkPin>,
    pub pelvis_offset_m: [f32; 3],
}

/// Optional layered `.bclip` pose override batch preserving mode (`additive`) and blend `weight`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PoseOverrideLayer {
    pub additive: bool,
    pub weight: f32,
    pub overrides: Vec<BonePoseOverride>,
}

/// Sub-scopes for Stage 5 facial bone arbitration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FacialSubScope {
    EyesGaze,
    MouthAudio,
    MouthContact,
}

/// Arbitration state for Stage 5 facial bone composition.
#[derive(Debug, Clone, Default)]
pub struct FacialArbitrationState {
    pub mouth_contact_active: bool,
}

impl FacialArbitrationState {
    /// Composite facial sub-scope layers, suppressing `MouthAudio` when `mouth_contact_active` is `true`.
    pub fn arbitrate_facial_overrides(
        &self,
        layers: &[(FacialSubScope, Vec<BonePoseOverride>)],
    ) -> Vec<BonePoseOverride> {
        let mut out = Vec::new();
        self.arbitrate_facial_overrides_into(layers, &mut out);
        out
    }

    /// Zero-alloc variant writing arbitrated facial overrides into `out`.
    pub fn arbitrate_facial_overrides_into(
        &self,
        layers: &[(FacialSubScope, Vec<BonePoseOverride>)],
        out: &mut Vec<BonePoseOverride>,
    ) {
        out.clear();
        for (scope, overrides) in layers {
            if self.mouth_contact_active && *scope == FacialSubScope::MouthAudio {
                continue;
            }
            out.extend_from_slice(overrides);
        }
    }
}

/// Pre-allocated scratch buffers for zero-reallocation 5-stage pose evaluation.
#[derive(Debug, Default)]
pub struct PoseEvalScratch {
    pub layers: Vec<PoseOverrideLayer>,
    pub bones: Vec<(u16, TransformPod)>,
    pub effectors: Vec<EffectorTarget>,
    pub final_overrides: Vec<BonePoseOverride>,
}

/// Input bundle for deterministic 5-stage pose layer stack evaluation.
#[derive(Debug)]
pub struct PoseLayerStackInput<'a> {
    pub role: &'a str,
    pub actor: EntityHandle,
    pub root: TransformPod,
    pub skel: SkeletonMetrics,
    pub posture: PostureState,
    /// Stage 1: base `.bclip` + inertializer layers.
    pub base_layers: &'a [PoseOverrideLayer],
    /// Stage 2: additive clip/corridor layers.
    pub additive_layers: &'a [PoseOverrideLayer],
    /// Stage 3: pelvis compensation offset in meters.
    pub pelvis_offset_m: [f32; 3],
    /// Stage 3: Two-Bone IK pins `(limb, target_world, pole_world, weight)`.
    pub ik_pins: &'a [(LimbSlot, [f32; 3], [f32; 3], f32)],
    /// Stage 3: Multi-Chain 6-DoF effectors.
    pub effectors: &'a [EffectorTarget],
    /// Stage 4: contact drivers + spring bone reactive layers.
    pub reactive_layers: &'a [PoseOverrideLayer],
    /// Stage 5: facial arbitration state.
    pub facial_state: FacialArbitrationState,
    /// Stage 5: facial sub-scope override layers.
    pub facial_layers: &'a [(FacialSubScope, Vec<BonePoseOverride>)],
}

fn rot_x(rad: f32) -> [f32; 4] {
    Quat::from_rotation_x(rad).to_array()
}

fn rot_override(bone_id: u16, rad_x: f32) -> BonePoseOverride {
    BonePoseOverride {
        bone_id,
        local_translation: None,
        local_rotation: Some(rot_x(rad_x)),
        local_scale: None,
        weight: 1.0,
    }
}

/// Build canonical parent-relative local base-pose overrides for `posture` parameterized
/// by `skel` in `z_up_rh` (`-Y` forward, `+Z` up, `Left = +X`, `Right = -X`).
///
/// Ensures scenes without `.bclip` files still evaluate accurate, height-scaled 3D postures
/// (`Wall` leaning back, `Kneeling` knees on ground, `Seated` 90-degree hips/knees,
/// `Prone` horizontal above ground, `Elevated` perched on raised surface) without ground clipping.
pub fn posture_base_pose_overrides(
    skel: SkeletonMetrics,
    posture: PostureState,
) -> Vec<BonePoseOverride> {
    let pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).max(0.20);
    let lower_leg = (skel.lower_leg_mm as f32 / 1000.0).max(0.20);
    let heel_z = skel.heel_offset_mm as f32 / 1000.0;
    let thigh_r = (skel.effective_thigh_radius_mm() as f32 / 1000.0).max(0.04);

    match posture {
        PostureState::Standing => Vec::new(),
        PostureState::Wall => {
            // Lean back toward +Y wall while keeping feet grounded slightly forward (-Y).
            let thigh_pitch = -0.14f32;
            let pelvis_pitch = -0.06f32;
            let leg_drop = upper_leg * (1.0 - (pelvis_pitch + thigh_pitch).cos())
                + lower_leg * (1.0 - 0.02f32.cos());
            let adj_pelvis_z = (pelvis_z - leg_drop).max(heel_z + 0.20);
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.04, adj_pelvis_z]),
                    local_rotation: Some(rot_x(pelvis_pitch)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE0, -0.04),
                rot_override(SKEL_SPINE1, -0.04),
                rot_override(SKEL_SPINE2, -0.03),
                rot_override(SKEL_SPINE3, -0.03),
                rot_override(SKEL_NECK_1, 0.09),
                rot_override(SKEL_HEAD, 0.09),
                rot_override(SKEL_L_THIGH, thigh_pitch),
                rot_override(SKEL_L_CALF, 0.22),
                rot_override(SKEL_L_FOOT, -0.02),
                rot_override(SKEL_R_THIGH, thigh_pitch),
                rot_override(SKEL_R_CALF, 0.22),
                rot_override(SKEL_R_FOOT, -0.02),
            ]
        }
        PostureState::Kneeling => {
            // Knees near ground; shins and plantarflexed feet rest horizontally back along +Y above ground_z.
            let rest_thigh_z = (pelvis_z - 0.02).max(heel_z + lower_leg + upper_leg * 0.5);
            let rest_knee_z = (heel_z + lower_leg).min(rest_thigh_z - 0.05);
            let thigh_to_knee = (rest_thigh_z - rest_knee_z).max(0.15);
            let target_knee_z = (thigh_r * 1.15).max(heel_z + thigh_r * 0.85 + 0.025);
            let adj_pelvis_z = target_knee_z + thigh_to_knee * 0.04f32.cos() + 0.022;
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.0, adj_pelvis_z]),
                    local_rotation: Some(rot_x(0.04)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE0, -0.02),
                rot_override(SKEL_SPINE1, -0.02),
                rot_override(SKEL_L_THIGH, -0.08),
                rot_override(SKEL_L_CALF, 1.61),
                rot_override(SKEL_L_FOOT, 1.57),
                rot_override(SKEL_R_THIGH, -0.08),
                rot_override(SKEL_R_CALF, 1.61),
                rot_override(SKEL_R_FOOT, 1.57),
                rot_override(SKEL_L_UPPER_ARM, -0.22),
                rot_override(SKEL_L_FOREARM, -0.45),
                rot_override(SKEL_R_UPPER_ARM, -0.22),
                rot_override(SKEL_R_FOREARM, -0.45),
            ]
        }
        PostureState::Seated => {
            // 90-degree hips (-Y) and 90-degree knees (-Z) with feet planted at heel height.
            let half_pi = std::f32::consts::FRAC_PI_2;
            let adj_pelvis_z = heel_z + lower_leg + 0.005;
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.05, adj_pelvis_z]),
                    local_rotation: Some(rot_x(-0.08)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE0, 0.08),
                rot_override(SKEL_L_THIGH, -half_pi + 0.08),
                rot_override(SKEL_L_CALF, half_pi),
                rot_override(SKEL_L_FOOT, 0.0),
                rot_override(SKEL_R_THIGH, -half_pi + 0.08),
                rot_override(SKEL_R_CALF, half_pi),
                rot_override(SKEL_R_FOOT, 0.0),
                rot_override(SKEL_L_UPPER_ARM, -0.28),
                rot_override(SKEL_L_FOREARM, -0.80),
                rot_override(SKEL_R_UPPER_ARM, -0.28),
                rot_override(SKEL_R_FOREARM, -0.80),
            ]
        }
        PostureState::Prone => {
            // Horizontal face-down along -Y/+Y: spine rests at max anterior skin thickness above ground_z
            // so belly/chest/head/toes all clear ground_z cleanly even on Heavy builds.
            let half_pi = std::f32::consts::FRAC_PI_2;
            let pi = std::f32::consts::PI;
            let ant_pelvis = skel.region_anterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0;
            let ant_belly = skel.region_anterior_mm(Some("SKEL_Spine1")) as f32 / 1000.0;
            let ant_chest = skel.region_anterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0;
            let adj_pelvis_z = ant_pelvis.max(ant_belly).max(ant_chest).max(0.14) + 0.02;
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.0, adj_pelvis_z]),
                    local_rotation: Some(rot_x(half_pi - 0.03)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE2, -0.05),
                rot_override(SKEL_SPINE3, -0.05),
                rot_override(SKEL_NECK_1, -0.15),
                rot_override(SKEL_HEAD, -0.20),
                rot_override(SKEL_L_THIGH, 0.0),
                rot_override(SKEL_L_CALF, 0.02),
                rot_override(SKEL_L_FOOT, half_pi - 0.15),
                rot_override(SKEL_R_THIGH, 0.0),
                rot_override(SKEL_R_CALF, 0.02),
                rot_override(SKEL_R_FOOT, half_pi - 0.15),
                rot_override(SKEL_L_UPPER_ARM, -pi + 0.30),
                rot_override(SKEL_L_FOREARM, -0.25),
                rot_override(SKEL_R_UPPER_ARM, -pi + 0.30),
                rot_override(SKEL_R_FOREARM, -0.25),
            ]
        }
        PostureState::Supine => {
            // Horizontal face-up along +Y/-Y: upright game entity with root/pelvis tilt so
            // back/glutes/head clear the supporting surface cleanly across body builds.
            let half_pi = std::f32::consts::FRAC_PI_2;
            let post_pelvis = skel.region_posterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0;
            let post_belly = skel.region_posterior_mm(Some("SKEL_Spine1")) as f32 / 1000.0;
            let post_chest = skel.region_posterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0;
            let adj_pelvis_z = post_pelvis.max(post_belly).max(post_chest).max(0.14) + 0.02;
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.0, adj_pelvis_z]),
                    local_rotation: Some(rot_x(-half_pi + 0.03)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE2, 0.04),
                rot_override(SKEL_SPINE3, 0.04),
                rot_override(SKEL_NECK_1, 0.12),
                rot_override(SKEL_HEAD, 0.15),
                rot_override(SKEL_L_THIGH, 0.05),
                rot_override(SKEL_L_CALF, 0.05),
                rot_override(SKEL_L_FOOT, -0.10),
                rot_override(SKEL_R_THIGH, 0.05),
                rot_override(SKEL_R_CALF, 0.05),
                rot_override(SKEL_R_FOOT, -0.10),
                rot_override(SKEL_L_UPPER_ARM, 0.12),
                rot_override(SKEL_L_FOREARM, -0.15),
                rot_override(SKEL_R_UPPER_ARM, 0.12),
                rot_override(SKEL_R_FOREARM, -0.15),
            ]
        }
        PostureState::AllFours => {
            // Hands and knees planted on supporting surface with near-horizontal torso carried
            // through pelvis pitch (keeping the RAGE entity capsule upright).
            let half_pi = std::f32::consts::FRAC_PI_2;
            let upper_leg_m = (skel.upper_leg_mm as f32 / 1000.0).max(0.32);
            let thigh_r = (skel.thigh_radius_mm.max(60) as f32 / 1000.0).clamp(0.06, 0.16);
            let adj_pelvis_z = (upper_leg_m + thigh_r).clamp(0.38, 0.62);
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.0, adj_pelvis_z]),
                    local_rotation: Some(rot_x(half_pi - 0.12)),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE1, -0.06),
                rot_override(SKEL_SPINE2, -0.06),
                rot_override(SKEL_NECK_1, -0.35),
                rot_override(SKEL_HEAD, -0.35),
                rot_override(SKEL_L_THIGH, -half_pi + 0.12),
                rot_override(SKEL_L_CALF, half_pi - 0.05),
                rot_override(SKEL_L_FOOT, 0.25),
                rot_override(SKEL_R_THIGH, -half_pi + 0.12),
                rot_override(SKEL_R_CALF, half_pi - 0.05),
                rot_override(SKEL_R_FOOT, 0.25),
                rot_override(SKEL_L_UPPER_ARM, -half_pi + 0.10),
                rot_override(SKEL_L_FOREARM, -0.08),
                rot_override(SKEL_R_UPPER_ARM, -half_pi + 0.10),
                rot_override(SKEL_R_FOREARM, -0.08),
            ]
        }
        PostureState::SideLying => {
            // Horizontal lateral rest (left side down) via pelvis roll + pitch while keeping
            // the game entity upright.
            let half_pi = std::f32::consts::FRAC_PI_2;
            let hip_half_m = (skel.hip_width_mm.max(260) as f32 / 2000.0).clamp(0.13, 0.28);
            let adj_pelvis_z = hip_half_m + 0.02;
            let side_q = (Quat::from_rotation_y(half_pi - 0.04) * Quat::from_rotation_x(0.08))
                .normalize()
                .to_array();
            vec![
                BonePoseOverride {
                    bone_id: SKEL_PELVIS,
                    local_translation: Some([0.0, 0.0, adj_pelvis_z]),
                    local_rotation: Some(side_q),
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_SPINE2, 0.05),
                rot_override(SKEL_NECK_1, 0.08),
                rot_override(SKEL_L_THIGH, -0.25),
                rot_override(SKEL_L_CALF, 0.35),
                rot_override(SKEL_R_THIGH, -0.35),
                rot_override(SKEL_R_CALF, 0.45),
                rot_override(SKEL_L_UPPER_ARM, -0.35),
                rot_override(SKEL_L_FOREARM, -0.45),
                rot_override(SKEL_R_UPPER_ARM, -0.20),
                rot_override(SKEL_R_FOREARM, -0.35),
            ]
        }
        PostureState::Elevated => {
            // Raised onto an elevated prop/surface (+0.45 m) with natural athletic stance.
            vec![
                BonePoseOverride {
                    bone_id: SKEL_ROOT,
                    local_translation: Some([0.0, 0.0, 0.45]),
                    local_rotation: None,
                    local_scale: None,
                    weight: 1.0,
                },
                rot_override(SKEL_L_THIGH, -0.08),
                rot_override(SKEL_L_CALF, 0.12),
                rot_override(SKEL_L_FOOT, -0.04),
                rot_override(SKEL_R_THIGH, -0.08),
                rot_override(SKEL_R_CALF, 0.12),
                rot_override(SKEL_R_FOOT, -0.04),
            ]
        }
    }
}

fn find_bone_idx(bones: &[(u16, TransformPod)], bone_id: u16) -> Option<usize> {
    bones.iter().position(|&(id, _)| id == bone_id)
}

fn rotation_arc_in_plane(from: Vec3, to: Vec3, fallback_axis: Vec3) -> Quat {
    let a = from.normalize_or(Vec3::NEG_Z);
    let b = to.normalize_or(Vec3::NEG_Z);
    let dot = a.dot(b);
    if dot < -0.999 {
        let axis = fallback_axis.normalize_or(Vec3::X);
        Quat::from_axis_angle(axis, std::f32::consts::PI)
    } else {
        Quat::from_rotation_arc(a, b)
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_two_bone_ik_to_bones(
    bones: &mut [(u16, TransformPod)],
    root: TransformPod,
    skel: SkeletonMetrics,
    limb: LimbSlot,
    target_world: Vec3,
    pole_world_override: Option<Vec3>,
    weight: f32,
    preserve_end_orientation: bool,
) -> Option<EvaluatedIkPin> {
    let w = if weight.is_finite() {
        weight.clamp(0.0, 1.0)
    } else {
        return None;
    };
    if w <= 1e-4 || !target_world.is_finite() {
        return None;
    }

    let (upper_id, mid_id, end_id) = limb_chain_bone_ids(limb);
    let ui = find_bone_idx(bones, upper_id)?;
    let mi = find_bone_idx(bones, mid_id)?;
    let ei = find_bone_idx(bones, end_id)?;

    let sol = solve_bone_space_ik_with_pole(
        &BoneSpaceIkInput {
            root_transform: root,
            skeleton: skel,
            limb,
            target_world,
            pole_hint_bone: None,
        },
        pole_world_override,
        bones,
    );

    let p_upper = bones[ui].1.position_vec3();
    let p_mid = bones[mi].1.position_vec3();
    let p_end = bones[ei].1.position_vec3();
    let rot_upper = bones[ui].1.rotation_quat();
    let rot_mid = bones[mi].1.rotation_quat();
    let rot_end = bones[ei].1.rotation_quat();

    let ik_mid = Vec3::from_array(sol.result.mid_joint);
    let ik_end = Vec3::from_array(sol.result.end_effector);

    let u_orig = p_mid - p_upper;
    let l_orig = p_end - p_mid;
    let u_ik = ik_mid - p_upper;
    let l_ik = ik_end - ik_mid;

    let bend_plane_axis = (ik_end - p_upper)
        .cross(ik_mid - p_upper)
        .normalize_or(Vec3::X);
    let q_u_delta = rotation_arc_in_plane(u_orig, u_ik, bend_plane_axis);
    let q_l_delta = rotation_arc_in_plane(l_orig, l_ik, bend_plane_axis);

    let q_u_blend = Quat::IDENTITY.slerp(q_u_delta, w).normalize();
    let q_l_blend = Quat::IDENTITY.slerp(q_l_delta, w).normalize();

    let new_mid = p_upper + q_u_blend * u_orig;
    let new_end = new_mid + q_l_blend * l_orig;

    bones[ui].1 = TransformPod::from_glam(p_upper, (q_u_blend * rot_upper).normalize());
    bones[mi].1 = TransformPod::from_glam(new_mid, (q_l_blend * rot_mid).normalize());
    let next_end_rot = if preserve_end_orientation {
        rot_end
    } else {
        (q_l_blend * rot_end).normalize()
    };
    bones[ei].1 = TransformPod::from_glam(new_end, next_end_rot);

    Some(EvaluatedIkPin {
        limb,
        target_world: target_world.to_array(),
        pole_world: sol.pole_world,
        weight: w,
        error_mm: sol.result.error_mm,
        bend_angle_deg: sol.result.bend_angle_deg,
        hyperextension_clamped: sol.result.hyperextension_clamped,
        pole_flip_detected: sol.result.pole_flip_detected,
    })
}

/// Evaluate a full 3D actor rig pose from posture base pose, bone pose overrides,
/// pelvis offset compensation (with grounded lower-body Two-Bone IK when standing),
/// and active Two-Bone IK pins.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_actor_rig_pose(
    role: &str,
    actor: EntityHandle,
    root: TransformPod,
    skel: SkeletonMetrics,
    posture: PostureState,
    pose_overrides: &[BonePoseOverride],
    pelvis_offset_m: [f32; 3],
    ik_pins: &[(LimbSlot, [f32; 3], [f32; 3], f32)],
) -> ActorRigPose {
    let layers = if pose_overrides.is_empty() {
        Vec::new()
    } else {
        vec![PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: pose_overrides.to_vec(),
        }]
    };
    evaluate_actor_rig_pose_with_layers(
        role,
        actor,
        root,
        skel,
        posture,
        &layers,
        pelvis_offset_m,
        ik_pins,
    )
}

/// Evaluate a full 3D actor rig pose with explicit override/additive clip layers.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_actor_rig_pose_with_layers(
    role: &str,
    actor: EntityHandle,
    root: TransformPod,
    skel: SkeletonMetrics,
    posture: PostureState,
    pose_layers: &[PoseOverrideLayer],
    pelvis_offset_m: [f32; 3],
    ik_pins: &[(LimbSlot, [f32; 3], [f32; 3], f32)],
) -> ActorRigPose {
    evaluate_actor_rig_pose_with_effectors(
        role,
        actor,
        root,
        skel,
        posture,
        pose_layers,
        pelvis_offset_m,
        ik_pins,
        &[],
    )
}

fn normalize_layers_into(
    out_layers: &mut Vec<PoseOverrideLayer>,
    sources: &[&[PoseOverrideLayer]],
    rest_pelvis_z: f32,
    pelvis_scale: f32,
) {
    let total: usize = sources.iter().map(|s| s.len()).sum();
    if out_layers.len() < total {
        out_layers.resize_with(total, || PoseOverrideLayer {
            additive: false,
            weight: 0.0,
            overrides: Vec::new(),
        });
    } else {
        out_layers.truncate(total);
    }
    let mut dst_idx = 0usize;
    for src_slice in sources {
        for layer in *src_slice {
            let dst = &mut out_layers[dst_idx];
            dst.additive = layer.additive;
            dst.weight = layer.weight;
            dst.overrides.clear();
            for ov in &layer.overrides {
                if !layer.additive && ov.bone_id == SKEL_PELVIS {
                    if let Some(t) = ov.local_translation {
                        // Negative Z deltas (e.g. kneeling `-0.48 m`, prone `-0.82 m`) and small
                        // positive deltas (`< 0.45 m`) are canonical rest-relative pelvis offsets;
                        // only values `>= 0.45 m` are legacy absolute ground-relative heights.
                        if t[2].is_finite() && t[2] < 0.45 && t[2] > -1.20 {
                            let mut adj = *ov;
                            adj.local_translation = Some([
                                t[0] * pelvis_scale,
                                t[1] * pelvis_scale,
                                rest_pelvis_z + t[2] * pelvis_scale,
                            ]);
                            dst.overrides.push(adj);
                            continue;
                        }
                    }
                }
                dst.overrides.push(*ov);
            }
            dst_idx += 1;
        }
    }
}

fn apply_single_layer_in_place(
    bones: &mut [(u16, TransformPod)],
    additive: bool,
    weight: f32,
    overrides: &[BonePoseOverride],
) {
    let global_w = if weight.is_finite() {
        weight.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if global_w <= 0.0 || overrides.is_empty() {
        return;
    }
    for ov in overrides {
        let Some(idx) = find_bone_idx(bones, ov.bone_id) else {
            continue;
        };
        let w = if ov.weight.is_finite() {
            (ov.weight * global_w).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if w <= 0.0 {
            continue;
        }
        let cur_pos = bones[idx].1.position_vec3();
        let cur_rot = bones[idx].1.rotation_quat();
        let mut next_pos = cur_pos;
        let mut next_rot = cur_rot;

        if let Some(t) = ov.local_translation {
            let tv = Vec3::from_array(t);
            if tv.is_finite() {
                let world_delta = cur_rot * (tv * w);
                if additive {
                    next_pos += world_delta;
                } else {
                    next_pos = cur_pos.lerp(cur_pos + cur_rot * tv, w);
                }
            }
        }
        if let Some(q) = ov.local_rotation {
            let qv = Quat::from_xyzw(q[0], q[1], q[2], q[3]);
            if qv.is_finite() && qv.length_squared() > 1e-8 {
                let mut qn = qv.normalize();
                if additive {
                    if qn.w < 0.0 {
                        qn = -qn;
                    }
                    let delta_q = Quat::IDENTITY.slerp(qn, w).normalize();
                    next_rot = (cur_rot * delta_q).normalize();
                } else {
                    if cur_rot.dot(qn) < 0.0 {
                        qn = -qn;
                    }
                    next_rot = cur_rot.slerp(qn, w).normalize();
                }
            }
        }

        if next_pos.is_finite() && next_rot.is_finite() {
            bones[idx].1 = TransformPod::from_glam(next_pos, next_rot);
        }
    }
}

/// Execute the deterministic 5-stage pose layer stack into pre-allocated [`PoseEvalScratch`] buffers:
/// 1. Base `.bclip` + inertializer layers
/// 2. Additive clip/corridor layers
/// 3. Pelvis compensation, stance grounding, Multi-Chain 6-DoF IK, and Two-Bone IK pins
/// 4. Contact drivers + spring bone reactive layers
/// 5. Facial arbitration (`EyesGaze`, `MouthAudio`, `MouthContact`)
pub fn evaluate_pose_layer_stack_into(
    scratch: &mut PoseEvalScratch,
    input: &PoseLayerStackInput<'_>,
) -> ActorRigPose {
    let skel = input.skel;
    let root = input.root;
    let posture = input.posture;

    // Stages 1 & 2: normalize rest-relative SKEL_Pelvis deltas scaled proportionally to leg length.
    let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let avg_pelvis_z =
        (SkeletonMetrics::preset_average().pelvis_height_mm as f32 / 1000.0).max(0.001);
    let pelvis_scale = (rest_pelvis_z / avg_pelvis_z).clamp(0.5, 1.8);
    let base_overrides = posture_base_pose_overrides(skel, posture);
    normalize_layers_into(
        &mut scratch.layers,
        &[input.base_layers, input.additive_layers],
        rest_pelvis_z,
        pelvis_scale,
    );

    let mut fk_layers: Vec<(&[BonePoseOverride], bool, f32)> =
        Vec::with_capacity(1 + scratch.layers.len());
    if !base_overrides.is_empty() {
        fk_layers.push((&base_overrides, false, 1.0));
    }
    for layer in &scratch.layers {
        fk_layers.push((&layer.overrides, layer.additive, layer.weight));
    }
    let solved_fk = solve_fk_world_bones_layered(root, skel, &fk_layers);
    scratch.bones.clear();
    scratch.bones.extend_from_slice(&solved_fk);

    // Stage 3: Pelvis offset, stance foot grounding, Multi-Chain IK, and Two-Bone IK pins.
    let raw_delta = Vec3::from_array(input.pelvis_offset_m);
    let delta = if raw_delta.is_finite() {
        raw_delta
    } else {
        Vec3::ZERO
    };
    let root_pos = root.position_vec3();
    let root_rot = root.rotation_quat();
    let heel_m = (skel.heel_offset_mm as f32 / 1000.0).clamp(0.015, 0.045);
    let min_foot_z = root_pos.z + heel_m;

    let planted_l_before =
        find_bone_idx(&scratch.bones, SKEL_L_FOOT).map(|i| scratch.bones[i].1.position_vec3());
    let planted_r_before =
        find_bone_idx(&scratch.bones, SKEL_R_FOOT).map(|i| scratch.bones[i].1.position_vec3());

    if delta.length_squared() > 1e-10 {
        for (id, tf) in &mut scratch.bones {
            if *id != SKEL_ROOT {
                let p = tf.position_vec3() + delta;
                *tf = TransformPod::from_glam(p, tf.rotation_quat());
            }
        }
    }

    if matches!(posture, PostureState::Standing | PostureState::Wall) {
        let cur_l =
            find_bone_idx(&scratch.bones, SKEL_L_FOOT).map(|i| scratch.bones[i].1.position_vec3());
        let cur_r =
            find_bone_idx(&scratch.bones, SKEL_R_FOOT).map(|i| scratch.bones[i].1.position_vec3());
        let needs_l_ground = delta.length_squared() > 1e-10
            || cur_l.is_some_and(|p| p.z < min_foot_z - 0.001);
        let needs_r_ground = delta.length_squared() > 1e-10
            || cur_r.is_some_and(|p| p.z < min_foot_z - 0.001);

        if needs_l_ground || needs_r_ground {
            let has_l_foot_pin = input
                .ik_pins
                .iter()
                .any(|&(limb, _, _, w)| limb == LimbSlot::LeftFoot && w >= 0.999);
            let has_r_foot_pin = input
                .ik_pins
                .iter()
                .any(|&(limb, _, _, w)| limb == LimbSlot::RightFoot && w >= 0.999);

            let arm_span = skel.arm_span_mm as f32 / 1000.0;
            let shoulder_x = (arm_span * 0.11).max(0.12);
            let hip_x = (shoulder_x * 0.48).max(0.08);
            let pel_z = (skel.pelvis_height_mm as f32 / 1000.0).max(0.20);

            if needs_l_ground && !has_l_foot_pin {
                if let Some(mut foot_target) = if delta.length_squared() > 1e-10 {
                    planted_l_before
                } else {
                    cur_l
                } {
                    foot_target.z = foot_target.z.max(min_foot_z);
                    let pole = root_pos + root_rot * Vec3::new(hip_x, -0.45, pel_z * 0.5);
                    apply_two_bone_ik_to_bones(
                        &mut scratch.bones,
                        root,
                        skel,
                        LimbSlot::LeftFoot,
                        foot_target,
                        Some(pole),
                        1.0,
                        true,
                    );
                }
            }
            if needs_r_ground && !has_r_foot_pin {
                if let Some(mut foot_target) = if delta.length_squared() > 1e-10 {
                    planted_r_before
                } else {
                    cur_r
                } {
                    foot_target.z = foot_target.z.max(min_foot_z);
                    let pole = root_pos + root_rot * Vec3::new(-hip_x, -0.45, pel_z * 0.5);
                    apply_two_bone_ik_to_bones(
                        &mut scratch.bones,
                        root,
                        skel,
                        LimbSlot::RightFoot,
                        foot_target,
                        Some(pole),
                        1.0,
                        true,
                    );
                }
            }
        }
    }

    scratch.effectors.clear();
    scratch.effectors.extend_from_slice(input.effectors);
    if !scratch.effectors.is_empty() {
        let ik_res = solve_multi_chain_ik(
            root,
            skel,
            &scratch.bones,
            &scratch.effectors,
            &MultiChainIkConfig::default(),
        );
        scratch.bones.clear();
        scratch.bones.extend_from_slice(&ik_res.bones);
    }

    let mut ik_pins_applied = Vec::new();
    for &(limb, target_arr, pole_arr, weight) in input.ik_pins {
        if !weight.is_finite() || weight <= 1e-4 {
            continue;
        }
        let target_world = Vec3::from_array(target_arr);
        let pole_v = Vec3::from_array(pole_arr);
        let pole_override =
            (pole_v.is_finite() && pole_v.length_squared() > 1e-10).then_some(pole_v);
        let preserve_end_orientation = matches!(limb, LimbSlot::LeftFoot | LimbSlot::RightFoot)
            && matches!(posture, PostureState::Standing | PostureState::Wall)
            && target_world.z <= root_pos.z + heel_m * 3.0;
        if let Some(diag) = apply_two_bone_ik_to_bones(
            &mut scratch.bones,
            root,
            skel,
            limb,
            target_world,
            pole_override,
            weight,
            preserve_end_orientation,
        ) {
            ik_pins_applied.push(diag);
        }
    }

    // Stage 4: Contact drivers + spring bone reactive layers.
    for layer in input.reactive_layers {
        apply_single_layer_in_place(
            &mut scratch.bones,
            layer.additive,
            layer.weight,
            &layer.overrides,
        );
    }

    // Stage 5: Facial arbitration.
    input
        .facial_state
        .arbitrate_facial_overrides_into(input.facial_layers, &mut scratch.final_overrides);
    if !scratch.final_overrides.is_empty() {
        apply_single_layer_in_place(&mut scratch.bones, false, 1.0, &scratch.final_overrides);
    }

    ActorRigPose {
        role: input.role.to_string(),
        actor: input.actor,
        root,
        posture,
        bones: scratch.bones.clone(),
        ik_pins_applied,
        pelvis_offset_m: delta.to_array(),
    }
}

/// Evaluate a full 3D actor rig pose with explicit override/additive clip layers and
/// multi-chain 6-DoF effectors.
#[allow(clippy::too_many_arguments)]
pub fn evaluate_actor_rig_pose_with_effectors(
    role: &str,
    actor: EntityHandle,
    root: TransformPod,
    skel: SkeletonMetrics,
    posture: PostureState,
    pose_layers: &[PoseOverrideLayer],
    pelvis_offset_m: [f32; 3],
    ik_pins: &[(LimbSlot, [f32; 3], [f32; 3], f32)],
    effectors: &[EffectorTarget],
) -> ActorRigPose {
    let mut scratch = PoseEvalScratch::default();
    let input = PoseLayerStackInput {
        role,
        actor,
        root,
        skel,
        posture,
        base_layers: pose_layers,
        additive_layers: &[],
        pelvis_offset_m,
        ik_pins,
        effectors,
        reactive_layers: &[],
        facial_state: FacialArbitrationState::default(),
        facial_layers: &[],
    };
    evaluate_pose_layer_stack_into(&mut scratch, &input)
}

/// Apply additional reactive/spring-bone/breathing [`PoseOverrideLayer`]s onto an already
/// evaluated [`ActorRigPose`] without disturbing base IK pins or pelvis offsets.
pub fn apply_reactive_bone_layers(
    base_pose: &ActorRigPose,
    _skel: SkeletonMetrics,
    extra_layers: &[PoseOverrideLayer],
) -> ActorRigPose {
    let mut out = base_pose.clone();
    for layer in extra_layers {
        apply_single_layer_in_place(&mut out.bones, layer.additive, layer.weight, &layer.overrides);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body_proxy::{ground_penetration_mm, ActorBodyVolume};
    use backlot_bridge::bones::SKEL_R_HAND;

    fn get_pos(pose: &ActorRigPose, id: u16) -> Vec3 {
        pose.bones
            .iter()
            .find(|(bid, _)| *bid == id)
            .unwrap()
            .1
            .position_vec3()
    }

    #[test]
    fn all_postures_maintain_ground_clearance_and_accurate_3d_silhouettes() {
        let builds = [
            SkeletonMetrics::preset_5ft0().with_body_build(backlot_bridge::BodyBuild::Skinny),
            SkeletonMetrics::preset_average(),
            SkeletonMetrics::preset_heavy(),
            SkeletonMetrics::preset_6ft5(),
        ];
        let postures = [
            PostureState::Standing,
            PostureState::Kneeling,
            PostureState::Seated,
            PostureState::Prone,
            PostureState::Wall,
            PostureState::Elevated,
        ];
        for skel in builds {
            for posture in postures {
                let pose = evaluate_actor_rig_pose(
                    "initiator",
                    EntityHandle::new(1, 1),
                    TransformPod::IDENTITY,
                    skel,
                    posture,
                    &[],
                    [0.0; 3],
                    &[],
                );
                let vol = ActorBodyVolume::from_rig_pose(&pose, skel);
                let gp = ground_penetration_mm(&vol, 0.0);
                assert!(
                    gp <= 1.0,
                    "posture {posture:?} on skel {}mm penetrated ground by {gp:.2}mm",
                    skel.shoulder_height_mm
                );
            }
        }

        let avg = SkeletonMetrics::preset_average();
        let seated = evaluate_actor_rig_pose(
            "a",
            EntityHandle::new(1, 1),
            TransformPod::IDENTITY,
            avg,
            PostureState::Seated,
            &[],
            [0.0; 3],
            &[],
        );
        let hip = get_pos(&seated, SKEL_L_THIGH);
        let knee = get_pos(&seated, SKEL_L_CALF);
        let foot = get_pos(&seated, SKEL_L_FOOT);
        assert!(knee.y < hip.y - 0.30, "seated thigh extends forward (-Y)");
        assert!((hip.z - knee.z).abs() < 0.05, "seated thigh horizontal");
        assert!(foot.z < knee.z - 0.35, "seated calf hangs down");

        let prone = evaluate_actor_rig_pose(
            "a",
            EntityHandle::new(1, 1),
            TransformPod::IDENTITY,
            avg,
            PostureState::Prone,
            &[],
            [0.0; 3],
            &[],
        );
        assert!(get_pos(&prone, SKEL_SPINE3).z < 0.30, "prone torso horizontal");
        assert!(get_pos(&prone, SKEL_HEAD).y < get_pos(&prone, SKEL_PELVIS).y);
        assert!(get_pos(&prone, SKEL_L_FOOT).y > get_pos(&prone, SKEL_PELVIS).y);
    }

    #[test]
    fn standing_pelvis_offset_keeps_feet_grounded_and_ik_pin_blends_cleanly() {
        let tall = SkeletonMetrics::preset_6ft5();
        let rest = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::IDENTITY,
            tall,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[],
        );
        let rest_l_foot = get_pos(&rest, SKEL_L_FOOT);
        let rest_r_foot = get_pos(&rest, SKEL_R_FOOT);
        let rest_uarm_len = (get_pos(&rest, SKEL_R_FOREARM) - get_pos(&rest, SKEL_R_UPPER_ARM)).length();
        let rest_farm_len = (get_pos(&rest, SKEL_R_HAND) - get_pos(&rest, SKEL_R_FOREARM)).length();

        let target_world = [0.0, -0.42, 1.32];
        let pole_world = [-0.25, 0.15, 1.25];
        let posed = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::IDENTITY,
            tall,
            PostureState::Standing,
            &[],
            [0.0, 0.0, -0.10],
            &[(LimbSlot::RightHand, target_world, pole_world, 1.0)],
        );
        assert!((get_pos(&posed, SKEL_PELVIS).z - (get_pos(&rest, SKEL_PELVIS).z - 0.10)).abs() < 1e-4);
        assert!((get_pos(&posed, SKEL_L_FOOT) - rest_l_foot).length() < 5e-3);
        assert!((get_pos(&posed, SKEL_R_FOOT) - rest_r_foot).length() < 5e-3);
        assert!((get_pos(&posed, SKEL_R_HAND) - Vec3::from_array(target_world)).length() < 5e-3);
        assert_eq!(posed.ik_pins_applied.len(), 1);
        assert!(posed.ik_pins_applied[0].error_mm < 5.0);

        // Mid-blend preserves exact arm segment lengths without shrinking.
        let half = evaluate_actor_rig_pose(
            "initiator",
            EntityHandle::new(1, 1),
            TransformPod::IDENTITY,
            tall,
            PostureState::Standing,
            &[],
            [0.0; 3],
            &[(LimbSlot::RightHand, target_world, pole_world, 0.5)],
        );
        let half_uarm_len = (get_pos(&half, SKEL_R_FOREARM) - get_pos(&half, SKEL_R_UPPER_ARM)).length();
        let half_farm_len = (get_pos(&half, SKEL_R_HAND) - get_pos(&half, SKEL_R_FOREARM)).length();
        assert!((half_uarm_len - rest_uarm_len).abs() < 1e-4);
        assert!((half_farm_len - rest_farm_len).abs() < 1e-4);
    }
}
