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
    island_solver::IslandLegFrame,
    manifest::PostureState,
};

/// Pair the emitted local poses with physical roots already applied by the mock.
/// Capturing a second snapshot would advance navigation and streaming again.
#[cfg(any(test, feature = "mock"))]
pub fn refresh_mock_pose_roots(
    bridge: &backlot_bridge::MockBridge,
    snapshot: &mut backlot_bridge::WorldSnapshot,
) {
    for actor in &mut snapshot.actors {
        if let Some(root) = bridge.actor_root(actor.handle) {
            actor.root = root;
        }
    }
}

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
    /// `true` when the Stage-1 `PRE_EXPR_IK` layer wrote this limb's end bone, so the pin was
    /// not re-solved here (the live Stage-2 pin is dropped for that limb) and `error_mm` is the
    /// measured distance from the evaluated end bone to `target_world`.
    #[serde(default)]
    pub pre_expr_ik: bool,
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
    /// Stage 1: base `.bclip` + inertializer layers (non-additive).
    pub base_layers: &'a [PoseOverrideLayer],
    /// Stage 1: the island solver's `PRE_EXPR_IK` layer, composited after every base layer and
    /// before the additive layers (live priority `18`, between partial masks `15` and additive
    /// `20`). Six-DoF effectors and Two-Bone IK pins whose end bone it writes are not re-solved
    /// in Stage 3, and standing grounding leaves its legs alone, exactly as the live Stage-2 pass
    /// drops them. Overrides must already be in the evaluator's rest basis (see
    /// `retarget_tpose_overrides_to_default_biped`).
    pub pre_expr_ik_layer: Option<&'a PoseOverrideLayer>,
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

// A positional clip can place the knee anywhere around the hip-ankle axis.
// For a floor correction, keep that bend direction instead of steering the
// knee toward the generic forward pole. Rotation-only legs and straight
// chains have no explicit, stable positional pole.
fn authored_ground_pole(
    layers: &[PoseOverrideLayer],
    bones: &[(u16, TransformPod)],
    limb: LimbSlot,
    target: Vec3,
) -> Option<Vec3> {
    let (hip, knee, foot) = limb_chain_bone_ids(limb);
    let authored = layers.iter().any(|layer| {
        !layer.additive && layer.weight.is_finite() && layer.weight > 0.0
            && [knee, foot].iter().all(|&id| {
                layer.overrides.iter().any(|ov| {
                    ov.bone_id == id && ov.weight.is_finite() && ov.weight > 0.0
                        && ov.local_translation.is_some_and(|v| Vec3::from_array(v).is_finite())
                })
            })
    });
    if !authored {
        return None;
    }
    let hip_pos = bones[find_bone_idx(bones, hip)?].1.position_vec3();
    let knee_pos = bones[find_bone_idx(bones, knee)?].1.position_vec3();
    let foot_pos = bones[find_bone_idx(bones, foot)?].1.position_vec3();
    let direction = (foot_pos - hip_pos).try_normalize()?;
    let axis = (target - hip_pos).try_normalize()?;
    let bend = knee_pos - hip_pos;
    let radial = bend - direction * bend.dot(direction);
    // Mirror the pole degeneracy guard in solve_two_bone_ik. There is no
    // unique shortest rotation if the new support reverses the limb.
    if radial.length_squared() <= 1e-6 || direction.dot(axis) < -0.999 {
        return None;
    }
    let pole = hip_pos + Quat::from_rotation_arc(direction, axis) * radial;
    pole.is_finite().then_some(pole)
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
        pre_expr_ik: false,
    })
}

/// Map an island-solver `PRE_EXPR_IK` layer (parent-local rotations in the canonical T-pose limb
/// basis: arms along `±X`, legs along `-Z`) onto [`backlot_bridge::bones::default_biped_local_bones`],
/// the rest basis [`evaluate_pose_layer_stack_into`] composes in. The live engine does the same
/// mapping when it resolves the layer onto the native skeleton.
///
/// Arms use [`backlot_bridge::retarget_tpose_overrides_to_default_biped`] (as `MockBridge` does).
/// Legs use the same telescoping rest-basis transform `q_rest = R_parent * q_canon * R_self^-1`,
/// with `R_self` rotating `-Z` onto the rest direction of the segment's child: the default biped's
/// knee sits ahead of the hip-ankle line, so composing canonical leg locals unmapped would land the
/// foot about a centimetre away from where the solver put it. Feet keep `R_self = IDENTITY` so the
/// solved world foot orientation is preserved.
pub fn retarget_pre_expr_ik_overrides_to_default_biped(
    skel: SkeletonMetrics,
    overrides: &mut [BonePoseOverride],
) {
    backlot_bridge::retarget_tpose_overrides_to_default_biped(skel, overrides);
    if !overrides.iter().any(|o| {
        matches!(
            o.bone_id,
            SKEL_L_THIGH | SKEL_L_CALF | SKEL_L_FOOT | SKEL_R_THIGH | SKEL_R_CALF | SKEL_R_FOOT
        )
    }) {
        return;
    }
    let local_rest = backlot_bridge::bones::default_biped_local_bones(skel);
    let rest_dir = |bone_id: u16| -> Vec3 {
        local_rest
            .iter()
            .find_map(|&(id, tf)| (id == bone_id).then(|| tf.position_vec3().normalize_or(Vec3::NEG_Z)))
            .unwrap_or(Vec3::NEG_Z)
    };
    let r_l_thigh = Quat::from_rotation_arc(Vec3::NEG_Z, rest_dir(SKEL_L_CALF));
    let r_l_calf = Quat::from_rotation_arc(Vec3::NEG_Z, rest_dir(SKEL_L_FOOT));
    let r_r_thigh = Quat::from_rotation_arc(Vec3::NEG_Z, rest_dir(SKEL_R_CALF));
    let r_r_calf = Quat::from_rotation_arc(Vec3::NEG_Z, rest_dir(SKEL_R_FOOT));
    for ov in overrides.iter_mut() {
        let (r_parent, r_self) = match ov.bone_id {
            SKEL_L_THIGH => (Quat::IDENTITY, r_l_thigh),
            SKEL_L_CALF => (r_l_thigh, r_l_calf),
            SKEL_L_FOOT => (r_l_calf, Quat::IDENTITY),
            SKEL_R_THIGH => (Quat::IDENTITY, r_r_thigh),
            SKEL_R_CALF => (r_r_thigh, r_r_calf),
            SKEL_R_FOOT => (r_r_calf, Quat::IDENTITY),
            _ => continue,
        };
        let Some(q) = ov
            .local_rotation
            .map(Quat::from_array)
            .filter(|q| q.is_finite() && q.length_squared() > 1e-12)
        else {
            continue;
        };
        ov.local_rotation = Some((r_parent * q.normalize() * r_self.inverse()).normalize().to_array());
    }
}

const PRE_EXPR_LIMBS: [LimbSlot; 4] = [
    LimbSlot::LeftHand,
    LimbSlot::RightHand,
    LimbSlot::LeftFoot,
    LimbSlot::RightFoot,
];

/// Limbs whose end bone the `PRE_EXPR_IK` layer writes, indexed by `LimbSlot as usize`. Mirrors
/// the live Stage-2 suppression test (`pre_expr_ik_indices.contains(&end_idx)`).
fn pre_expr_ik_written_limbs(layer: Option<&PoseOverrideLayer>) -> [bool; 4] {
    let mut out = [false; 4];
    let Some(layer) = layer else {
        return out;
    };
    if !layer.weight.is_finite() || layer.weight <= 1e-4 {
        return out;
    }
    for limb in PRE_EXPR_LIMBS {
        let (_, _, end_id) = limb_chain_bone_ids(limb);
        out[limb as usize] = layer.overrides.iter().any(|o| o.bone_id == end_id);
    }
    out
}

/// `true` when `bone_id` is the end bone of a limb the `PRE_EXPR_IK` layer wrote.
fn is_pre_expr_written_end(written: &[bool; 4], bone_id: u16) -> bool {
    PRE_EXPR_LIMBS
        .iter()
        .any(|&limb| written[limb as usize] && limb_chain_bone_ids(limb).2 == bone_id)
}

/// Measure (without solving) a pin on a limb the `PRE_EXPR_IK` layer drove.
fn measure_pre_expr_pin(
    bones: &[(u16, TransformPod)],
    limb: LimbSlot,
    target_world: Vec3,
    pole_world: [f32; 3],
    weight: f32,
) -> Option<EvaluatedIkPin> {
    let (upper_id, mid_id, end_id) = limb_chain_bone_ids(limb);
    let p_upper = bones[find_bone_idx(bones, upper_id)?].1.position_vec3();
    let p_mid = bones[find_bone_idx(bones, mid_id)?].1.position_vec3();
    let p_end = bones[find_bone_idx(bones, end_id)?].1.position_vec3();
    let err = (p_end - target_world).length() * 1000.0;
    let bend = (p_mid - p_upper).angle_between(p_end - p_mid).to_degrees();
    Some(EvaluatedIkPin {
        limb,
        target_world: target_world.to_array(),
        pole_world,
        weight: weight.clamp(0.0, 1.0),
        error_mm: if err.is_finite() { err } else { f32::MAX },
        bend_angle_deg: if bend.is_finite() { bend } else { 0.0 },
        hyperextension_clamped: false,
        pole_flip_detected: false,
        pre_expr_ik: true,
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

fn canonical_pelvis_metrics(skel: SkeletonMetrics) -> (f32, f32) {
    let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let avg_pelvis_z =
        (SkeletonMetrics::preset_average().pelvis_height_mm as f32 / 1000.0).max(0.001);
    let pelvis_scale = (rest_pelvis_z / avg_pelvis_z).clamp(0.5, 1.8);
    (rest_pelvis_z, pelvis_scale)
}

// Canonical clips use rest-relative displacements in this interval. Legacy
// absolute heights and out-of-range inputs pass through the evaluator unchanged.
pub(crate) fn normalize_pelvis_translation(t: [f32; 3], rest_z: f32, scale: f32) -> [f32; 3] {
    if t[2] > -1.20 && t[2] < 0.45 {
        [t[0] * scale, t[1] * scale, rest_z + t[2] * scale]
    } else {
        t
    }
}

/// Actor-local leg frame for offline canonical playback of one override layer.
/// A native animation underlay cannot be inferred from the declared posture.
pub(crate) fn canonical_clip_pelvis(
    skel: SkeletonMetrics,
    posture: PostureState,
    overrides: &[BonePoseOverride],
    layer_weight: f32,
) -> Option<IslandLegFrame> {
    if skel.pelvis_height_mm == 0 || !layer_weight.is_finite() || layer_weight <= 0.0 {
        return None;
    }
    let mut channel = None;
    let mut rotation = None;
    for ov in overrides {
        if !matches!(ov.bone_id, SKEL_ROOT | SKEL_PELVIS) {
            continue;
        }
        if !ov.weight.is_finite() || ov.local_scale.is_some_and(|s| s != [1.0; 3]) {
            return None;
        }
        if let Some(q) = ov.local_rotation.map(Quat::from_array) {
            let norm = q.length_squared();
            if !norm.is_finite() || norm <= 1e-8
                || (ov.bone_id == SKEL_ROOT && q.xyz() != Vec3::ZERO)
            {
                return None;
            }
            if ov.bone_id == SKEL_PELVIS && rotation.replace((q.normalize(), ov.weight)).is_some() {
                return None;
            }
        }
        if let Some(t) = ov.local_translation {
            if ov.bone_id == SKEL_ROOT {
                if t != [0.0; 3] {
                    return None;
                }
            } else if channel.replace((t, ov.weight)).is_some() {
                return None;
            }
        }
    }
    let (t, weight) = channel?;
    let w = (layer_weight.clamp(0.0, 1.0) * weight).clamp(0.0, 1.0);
    if w <= 0.0 || !Vec3::from_array(t).is_finite() || t[2] <= -1.20 {
        return None;
    }
    let (rest_z, scale) = canonical_pelvis_metrics(skel);
    let base = posture_base_pose_overrides(skel, posture);
    // Elevated postures translate the root, outside this single-channel model.
    if base.iter().any(|ov| ov.bone_id == SKEL_ROOT) {
        return None;
    }
    let pelvis = base.iter().find(|ov| ov.bone_id == SKEL_PELVIS);
    let underlay = pelvis.and_then(|ov| ov.local_translation)
        .map_or(Vec3::Z * rest_z, Vec3::from_array);
    let target = Vec3::from_array(normalize_pelvis_translation(t, rest_z, scale));
    let blended = underlay.lerp(target, w);
    // Match solve_fk_world_bones_layered, blending once from the declared posture.
    // The live snapshot may already contain last tick's partially blended pitch.
    let mut q = pelvis.and_then(|ov| ov.local_rotation)
        .map_or(Quat::IDENTITY, |v| Quat::from_array(v).normalize());
    if let Some((target, weight)) = rotation {
        let w = (layer_weight.clamp(0.0, 1.0) * weight).clamp(0.0, 1.0);
        q = q.slerp(target, w).normalize();
    }
    if !blended.is_finite() || !q.is_normalized() {
        return None;
    }
    // Compose the leg from the same posture as the pelvis. Reblending
    // last tick's solved locals here can pitch the toe through the floor
    // even when the ankle is exactly on its pin.
    let foot_relative = |chain: [u16; 3]| {
        let mut relative = Quat::IDENTITY;
        for bone in chain {
            let mut local = base.iter().find(|ov| ov.bone_id == bone)
                .and_then(|ov| ov.local_rotation)
                .map_or(Quat::IDENTITY, Quat::from_array);
            for ov in overrides.iter().filter(|ov| ov.bone_id == bone) {
                if let Some(rot) = ov.local_rotation {
                    let target = Quat::from_array(rot);
                    if !ov.weight.is_finite() || !target.is_finite() || target.length_squared() <= 1e-8 {
                        return None;
                    }
                    let w = (layer_weight.clamp(0.0, 1.0) * ov.weight).clamp(0.0, 1.0);
                    local = local.slerp(target.normalize(), w).normalize();
                }
            }
            relative = (relative * local).normalize();
        }
        Some(relative)
    };
    Some(IslandLegFrame {
        pelvis_local: blended,
        pelvis_rotation: Some(q),
        feet_relative: [
            foot_relative([SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT]),
            foot_relative([SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT]),
        ],
    })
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
                let mut adj = *ov;
                if !layer.additive && ov.bone_id == SKEL_PELVIS {
                    adj.local_translation = ov.local_translation.map(|t| {
                        normalize_pelvis_translation(t, rest_pelvis_z, pelvis_scale)
                    });
                }
                dst.overrides.push(adj);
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
/// 1. Base `.bclip` + inertializer layers, then the optional Stage-1 `PRE_EXPR_IK` layer
/// 2. Additive clip/corridor layers
/// 3. Pelvis compensation, stance grounding, Multi-Chain 6-DoF IK, and Two-Bone IK pins
/// 4. Contact drivers + spring bone reactive layers
/// 5. Facial arbitration (`EyesGaze`, `MouthAudio`, `MouthContact`)
pub fn evaluate_pose_layer_stack_into(
    scratch: &mut PoseEvalScratch,
    input: &PoseLayerStackInput<'_>,
) -> ActorRigPose {
    evaluate_stack(scratch, input, false)
}

/// Paired takes own foot placement and provide pelvis displacements in metres.
pub fn evaluate_shared_origin_stack_into(
    scratch: &mut PoseEvalScratch,
    input: &PoseLayerStackInput<'_>,
) -> ActorRigPose {
    evaluate_stack(scratch, input, true)
}

fn evaluate_stack(
    scratch: &mut PoseEvalScratch,
    input: &PoseLayerStackInput<'_>,
    shared: bool,
) -> ActorRigPose {
    let skel = input.skel;
    let root = input.root;
    let posture = input.posture;

    // Stages 1 & 2: normalize rest-relative SKEL_Pelvis deltas scaled proportionally to leg length.
    let (rest_pelvis_z, pelvis_scale) = canonical_pelvis_metrics(skel);
    let base_overrides = posture_base_pose_overrides(skel, posture);
    // Live composition order: base / partial overrides, then `PRE_EXPR_IK`, then additive.
    let pre_expr_slice: &[PoseOverrideLayer] = input
        .pre_expr_ik_layer
        .map_or(&[], std::slice::from_ref);
    let pre_expr_written = pre_expr_ik_written_limbs(input.pre_expr_ik_layer);
    normalize_layers_into(
        &mut scratch.layers,
        &[input.base_layers, pre_expr_slice, input.additive_layers],
        rest_pelvis_z,
        if shared { 1.0 } else { pelvis_scale },
    );

    if shared {
        for layer in scratch.layers.iter_mut().take(input.base_layers.len()) {
            if !layer.additive {
                retarget_pre_expr_ik_overrides_to_default_biped(skel, &mut layer.overrides);
            }
        }
    }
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

    if !shared && matches!(posture, PostureState::Standing | PostureState::Wall) {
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

            // A leg the `PRE_EXPR_IK` layer wrote was already solved for the shifted pelvis (the
            // island rig adds the pelvis offset before solving, and live Stage 2 applies the same
            // offset afterwards without any foot grounding): grounding it here would drag the
            // foot back to its pre-offset position.
            if needs_l_ground && !has_l_foot_pin && !pre_expr_written[LimbSlot::LeftFoot as usize] {
                if let Some(mut foot_target) = if delta.length_squared() > 1e-10 {
                    planted_l_before
                } else {
                    cur_l
                } {
                    foot_target.z = foot_target.z.max(min_foot_z);
                    let pole = authored_ground_pole(
                        input.base_layers, &scratch.bones, LimbSlot::LeftFoot, foot_target,
                    ).unwrap_or_else(|| root_pos + root_rot * Vec3::new(hip_x, -0.45, pel_z * 0.5));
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
            if needs_r_ground && !has_r_foot_pin && !pre_expr_written[LimbSlot::RightFoot as usize]
            {
                if let Some(mut foot_target) = if delta.length_squared() > 1e-10 {
                    planted_r_before
                } else {
                    cur_r
                } {
                    foot_target.z = foot_target.z.max(min_foot_z);
                    let pole = authored_ground_pole(
                        input.base_layers, &scratch.bones, LimbSlot::RightFoot, foot_target,
                    ).unwrap_or_else(|| root_pos + root_rot * Vec3::new(-hip_x, -0.45, pel_z * 0.5));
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
    // Live Stage 2 drops six-DoF effectors whose end bone the `PRE_EXPR_IK` layer wrote.
    scratch
        .effectors
        .retain(|e| !is_pre_expr_written_end(&pre_expr_written, e.source_bone_id));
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
        // Live Stage 2 drops pins whose end bone the `PRE_EXPR_IK` layer wrote; they are
        // measured on the final pose below instead.
        if pre_expr_written[limb as usize] {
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

    // Pins on limbs the `PRE_EXPR_IK` layer drove: report how far the island solver's limb, as
    // composed above, ends from the commanded target.
    if pre_expr_written.iter().any(|&w| w) {
        for &(limb, target_arr, pole_arr, weight) in input.ik_pins {
            if !weight.is_finite() || weight <= 1e-4 || !pre_expr_written[limb as usize] {
                continue;
            }
            let target_world = Vec3::from_array(target_arr);
            if !target_world.is_finite() {
                continue;
            }
            if let Some(diag) =
                measure_pre_expr_pin(&scratch.bones, limb, target_world, pole_arr, weight)
            {
                ik_pins_applied.push(diag);
            }
        }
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
        pre_expr_ik_layer: None,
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
    fn grounding_falls_back_for_incomplete_or_singular_poles() {
        let mut layer = PoseOverrideLayer {
            additive: false,
            weight: 1.,
            overrides: vec![rot_override(SKEL_L_CALF, Quat::IDENTITY),
                            rot_override(SKEL_L_FOOT, Quat::IDENTITY)],
        };
        let hip = Vec3::Z;
        let knee = Vec3::new(0.2, 0., 0.5);
        let pole = |layer: &PoseOverrideLayer, mid, target| {
            let bones = [(SKEL_L_THIGH, hip), (SKEL_L_CALF, mid), (SKEL_L_FOOT, Vec3::ZERO)]
                .map(|(id, p)| (id, TransformPod::from_glam(p, Quat::IDENTITY)));
            authored_ground_pole(
                std::slice::from_ref(layer), &bones, LimbSlot::LeftFoot, target,
            )
        };
        layer.overrides[0].local_translation = Some((knee - hip).to_array());
        assert!(pole(&layer, knee, Vec3::ZERO).is_none());
        layer.overrides[1].local_translation = Some((-knee).to_array());
        assert!(pole(&layer, knee, Vec3::ZERO).is_some());
        assert!(pole(&layer, hip * 0.5, Vec3::ZERO).is_none());
        assert!(pole(&layer, knee, hip * 2.).is_none());
        layer.additive = true;
        assert!(pole(&layer, knee, Vec3::ZERO).is_none());
        layer.additive = false;
        layer.weight = 0.;
        assert!(pole(&layer, knee, Vec3::ZERO).is_none());
    }

    #[test]
    fn grounding_preserves_an_authored_lateral_knee_bend() {
        let skel = SkeletonMetrics::preset_average();
        let root = TransformPod::from_glam(
            Vec3::new(1.2, -0.3, 0.7),
            Quat::from_rotation_z(0.71),
        );
        for (hip, knee, ankle, side) in [
            (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT, 1.0),
            (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT, -1.0),
        ] {
            let joint = |bone, x, z| BonePoseOverride {
                local_translation: Some([x, 0., z]),
                ..rot_override(bone, Quat::IDENTITY)
            };
            // An ankle three millimetres below its support should rise without
            // turning a bent knee from sideways to straight ahead.
            let layer = [
                joint(hip, side * 0.1, -0.108),
                joint(knee, side * 0.19, -0.41),
                joint(ankle, -side * 0.19, -0.41),
            ];
            let fk = solve_fk_world_bones_layered(root, skel, &[(&layer, false, 1.)]);
            let before = |id| fk.iter().find(|(b, _)| *b == id).unwrap().1.position_vec3();
            let pose = evaluate_actor_rig_pose(
                "actor", EntityHandle::new(1, 1), root, skel, PostureState::Standing,
                &layer, [0.; 3], &[],
            );
            let target = before(ankle) + Vec3::Z * 0.003;
            assert!(get_pos(&pose, ankle).distance(target) < 0.0001);
            let drift = get_pos(&pose, knee).distance(before(knee));
            assert!(drift < 0.005, "ground correction moved knee by {drift} m");
            for (from, to) in [(hip, knee), (knee, ankle)] {
                let original = before(from).distance(before(to));
                let actual = get_pos(&pose, from).distance(get_pos(&pose, to));
                assert!((original - actual).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn canonical_clip_pelvis_matches_composed_posture_and_clip() {
        for skel in [SkeletonMetrics::preset_5ft0(), SkeletonMetrics::preset_6ft5()] {
            for posture in [
                PostureState::Standing,
                PostureState::Seated,
                PostureState::Kneeling,
                PostureState::Prone,
            ] {
                for (z, weight, layer_weight) in [
                    (-0.48, 1.0, 1.0),
                    (-0.16, 0.6, 0.4),
                    (0.45, 0.5, 1.5),
                    (0.83, 1.5, 0.5),
                ] {
                    let layer = PoseOverrideLayer {
                        additive: false,
                        weight: layer_weight,
                        overrides: vec![BonePoseOverride {
                            local_translation: Some([0.06, -0.03, z]),
                            weight,
                            ..rot_override(SKEL_PELVIS, Quat::from_rotation_y(0.19))
                        },
                            rot_override(SKEL_L_THIGH, Quat::from_rotation_z(0.11)),
                            rot_override(SKEL_L_CALF, Quat::from_rotation_x(0.24)),
                            rot_override(SKEL_L_FOOT, Quat::from_rotation_y(-0.17)),
                            rot_override(SKEL_R_FOOT, Quat::from_rotation_x(-0.12)),
                        ],
                    };
                    let local = canonical_clip_pelvis(skel, posture, &layer.overrides, layer_weight)
                        .expect("valid canonical pelvis track");
                    let pose = evaluate_actor_rig_pose_with_layers(
                        "initiator",
                        EntityHandle::new(1, 1),
                        TransformPod::IDENTITY,
                        skel,
                        posture,
                        &[layer],
                        [0.0; 3],
                        &[],
                    );
                    let parent = local.pelvis_rotation.unwrap();
                    assert!(parent.dot(get_rot(&pose, SKEL_PELVIS)).abs() > 0.999999);
                    for (side, id) in [SKEL_L_FOOT, SKEL_R_FOOT].into_iter().enumerate() {
                        let foot = parent * local.feet_relative[side].unwrap();
                        assert!(foot.dot(get_rot(&pose, id)).abs() > 0.999999);
                    }
                    assert!(local.pelvis_local.distance(get_pos(&pose, SKEL_PELVIS)) < 1e-6,
                        "posture {posture:?}, z {z}, weights {weight} x {layer_weight}");
                }
            }
        }
    }

    #[test]
    fn canonical_clip_pelvis_declines_ambiguous_or_invalid_tracks() {
        let skel = SkeletonMetrics::preset_average();
        let track = BonePoseOverride {
            local_translation: Some([0.0, 0.0, -0.1]),
            ..rot_override(SKEL_PELVIS, Quat::IDENTITY)
        };
        let resolve = |ovs: &[BonePoseOverride], w| {
            canonical_clip_pelvis(skel, PostureState::Standing, ovs, w)
        };
        assert!(resolve(&[], 1.0).is_none());
        assert!(resolve(&[track, track], 1.0).is_none());
        assert!(resolve(&[track, rot_override(SKEL_PELVIS, Quat::IDENTITY)], 1.0).is_none());
        assert!(resolve(&[track, rot_override(SKEL_ROOT, Quat::from_rotation_z(0.1))], 1.0).is_none());
        assert!(canonical_clip_pelvis(skel, PostureState::Elevated, &[track], 1.0).is_none());
        for w in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert!(resolve(&[track], w).is_none());
            assert!(resolve(&[BonePoseOverride { weight: w, ..track }], 1.0).is_none());
        }
        for bad in [
            BonePoseOverride { local_translation: None, ..track },
            BonePoseOverride { local_translation: Some([f32::NAN, 0.0, 0.0]), ..track },
            BonePoseOverride { local_rotation: Some([0.0; 4]), ..track },
            BonePoseOverride { local_scale: Some([2.0; 3]), ..track },
        ] {
            assert!(resolve(&[bad], 1.0).is_none());
        }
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

    fn get_rot(pose: &ActorRigPose, id: u16) -> Quat {
        pose.bones
            .iter()
            .find(|(bid, _)| *bid == id)
            .unwrap()
            .1
            .rotation_quat()
    }

    fn quat_close(a: Quat, b: Quat, tol: f32) -> bool {
        a.dot(b).abs() > 1.0 - tol
    }

    fn rot_override(bone_id: u16, q: Quat) -> BonePoseOverride {
        BonePoseOverride::new(bone_id, None, Some(q.normalize().to_array()), 1.0)
    }

    fn layer(weight: f32, additive: bool, overrides: Vec<BonePoseOverride>) -> PoseOverrideLayer {
        PoseOverrideLayer {
            additive,
            weight,
            overrides,
        }
    }

    /// Stage-1 style right-arm layer (evaluator rest basis) that writes the hand end bone.
    fn right_arm_layer(weight: f32) -> PoseOverrideLayer {
        layer(
            weight,
            false,
            vec![
                rot_override(SKEL_R_UPPER_ARM, Quat::from_rotation_y(0.7) * Quat::from_rotation_z(0.4)),
                rot_override(SKEL_R_FOREARM, Quat::from_rotation_z(-1.1)),
                rot_override(SKEL_R_HAND, Quat::IDENTITY),
            ],
        )
    }

    /// Stage-1 style left-leg layer (evaluator rest basis) that writes the foot end bone.
    fn left_leg_layer() -> PoseOverrideLayer {
        layer(
            1.0,
            false,
            vec![
                rot_override(SKEL_L_THIGH, Quat::from_rotation_x(-0.5)),
                rot_override(SKEL_L_CALF, Quat::from_rotation_x(0.8)),
                rot_override(SKEL_L_FOOT, Quat::from_rotation_x(-0.3)),
            ],
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn eval_stack(
        skel: SkeletonMetrics,
        base: &[PoseOverrideLayer],
        pre_expr: Option<&PoseOverrideLayer>,
        additive: &[PoseOverrideLayer],
        pelvis_offset_m: [f32; 3],
        pins: &[(LimbSlot, [f32; 3], [f32; 3], f32)],
        effectors: &[EffectorTarget],
    ) -> ActorRigPose {
        let mut scratch = PoseEvalScratch::default();
        evaluate_pose_layer_stack_into(
            &mut scratch,
            &PoseLayerStackInput {
                role: "initiator",
                actor: EntityHandle::new(1, 1),
                root: TransformPod::IDENTITY,
                skel,
                posture: PostureState::Standing,
                base_layers: base,
                pre_expr_ik_layer: pre_expr,
                additive_layers: additive,
                pelvis_offset_m,
                ik_pins: pins,
                effectors,
                reactive_layers: &[],
                facial_state: FacialArbitrationState::default(),
                facial_layers: &[],
            },
        )
    }

    fn hand_effector(target: Vec3) -> EffectorTarget {
        EffectorTarget {
            source_bone_id: SKEL_R_HAND,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: target,
            target_rot: None,
            position_weight: 1.0,
            orientation_weight: 0.0,
            align_mode: crate::ik::EffectorAlignMode::PositionOnly,
        }
    }

    #[test]
    fn pre_expr_ik_layer_is_followed_instead_of_offline_pin_and_effector_solve() {
        let skel = SkeletonMetrics::preset_average();
        let arm = right_arm_layer(1.0);
        let layer_only = eval_stack(skel, &[], Some(&arm), &[], [0.0; 3], &[], &[]);
        let layer_hand = get_pos(&layer_only, SKEL_R_HAND);

        // The commanded goal sits where the island solver put the hand: measured, not re-solved.
        let pole = [-0.4, 0.2, 1.2];
        let on_target = eval_stack(
            skel,
            &[],
            Some(&arm),
            &[],
            [0.0; 3],
            &[(LimbSlot::RightHand, layer_hand.to_array(), pole, 1.0)],
            &[hand_effector(layer_hand)],
        );
        assert!((get_pos(&on_target, SKEL_R_HAND) - layer_hand).length() < 1e-5);
        assert_eq!(on_target.ik_pins_applied.len(), 1);
        let pin = &on_target.ik_pins_applied[0];
        assert!(pin.pre_expr_ik, "layer-driven pin must be flagged");
        assert!(pin.error_mm < 0.01, "on-target layer error {}", pin.error_mm);

        // A deliberately wrong layer: the goal is 25 cm away. The offline solver would reach it;
        // the evaluator must keep the layer's hand and report the miss.
        let goal = layer_hand + Vec3::new(0.0, -0.25, 0.0);
        let without_layer = eval_stack(
            skel,
            &[],
            None,
            &[],
            [0.0; 3],
            &[(LimbSlot::RightHand, goal.to_array(), pole, 1.0)],
            &[hand_effector(goal)],
        );
        assert!(
            get_pos(&without_layer, SKEL_R_HAND).distance(layer_hand) > 0.05,
            "control: without the layer the offline solve moves the hand"
        );
        assert!(!without_layer.ik_pins_applied[0].pre_expr_ik);

        let wrong = eval_stack(
            skel,
            &[],
            Some(&arm),
            &[],
            [0.0; 3],
            &[(LimbSlot::RightHand, goal.to_array(), pole, 1.0)],
            &[hand_effector(goal)],
        );
        assert!(
            (get_pos(&wrong, SKEL_R_HAND) - layer_hand).length() < 1e-5,
            "neither the effector nor the pin may move a layer-written hand"
        );
        let pin = &wrong.ik_pins_applied[0];
        assert!(pin.pre_expr_ik);
        assert!((pin.error_mm - 250.0).abs() < 0.5, "measured error {}", pin.error_mm);
    }

    #[test]
    fn pre_expr_ik_leg_under_pelvis_offset_is_not_regrounded_or_repinned() {
        let skel = SkeletonMetrics::preset_average();
        let leg = left_leg_layer();
        let delta = Vec3::new(0.0, -0.03, -0.10);
        let layer_only = eval_stack(skel, &[], Some(&leg), &[], [0.0; 3], &[], &[]);
        let layer_foot = get_pos(&layer_only, SKEL_L_FOOT);
        let rest = eval_stack(skel, &[], None, &[], [0.0; 3], &[], &[]);
        let rest_foot = get_pos(&rest, SKEL_L_FOOT);

        let foot_goal = rest_foot + Vec3::new(0.05, -0.10, 0.0);
        let pins = [(LimbSlot::LeftFoot, foot_goal.to_array(), [0.0; 3], 1.0)];
        let posed = eval_stack(skel, &[], Some(&leg), &[], delta.to_array(), &pins, &[]);
        // The island rig solved the leg for the shifted pelvis; live Stage 2 shifts the whole
        // limb with the pelvis and neither grounds nor re-pins it.
        assert!(
            (get_pos(&posed, SKEL_L_FOOT) - (layer_foot + delta)).length() < 1e-4,
            "layer foot moved: {:?} vs {:?}",
            get_pos(&posed, SKEL_L_FOOT),
            layer_foot + delta
        );
        let pin = &posed.ik_pins_applied[0];
        assert!(pin.pre_expr_ik);
        assert!(
            (pin.error_mm - (layer_foot + delta).distance(foot_goal) * 1000.0).abs() < 0.1,
            "pin error must be the end-bone-to-target distance"
        );

        // Control: without the layer the same offset is grounded back to the planted foot.
        let grounded = eval_stack(skel, &[], None, &[], delta.to_array(), &[], &[]);
        assert!((get_pos(&grounded, SKEL_L_FOOT) - rest_foot).length() < 5e-3);
        // The other leg (not written by the layer) is still grounded with the layer present.
        assert!((get_pos(&posed, SKEL_R_FOOT) - get_pos(&rest, SKEL_R_FOOT)).length() < 5e-3);
    }

    #[test]
    fn pre_expr_ik_layer_weight_blends_and_zero_or_empty_removes_it() {
        let skel = SkeletonMetrics::preset_average();
        let full = right_arm_layer(1.0);
        let half = right_arm_layer(0.5);
        let zero = right_arm_layer(0.0);
        let empty = layer(1.0, false, Vec::new());
        let q_full = Quat::from_array(full.overrides[0].local_rotation.unwrap());
        let goal = [-0.3, -0.35, 1.2];
        let pins = [(LimbSlot::RightHand, goal, [-0.4, 0.2, 1.2], 1.0)];

        let none = eval_stack(skel, &[], None, &[], [0.0; 3], &pins, &[]);
        let at_half = eval_stack(skel, &[], Some(&half), &[], [0.0; 3], &pins, &[]);
        // Rest locals are identity, so the upper arm's world rotation is its blended local.
        assert!(quat_close(
            get_rot(&at_half, SKEL_R_UPPER_ARM),
            Quat::IDENTITY.slerp(q_full, 0.5),
            1e-5
        ));
        assert!(at_half.ik_pins_applied[0].pre_expr_ik);
        assert!((at_half.ik_pins_applied[0].weight - 1.0).abs() < 1e-6);

        for removed in [&zero, &empty] {
            let pose = eval_stack(skel, &[], Some(removed), &[], [0.0; 3], &pins, &[]);
            assert_eq!(pose.bones, none.bones, "a zero-weight or empty layer must be inert");
            assert!(!pose.ik_pins_applied[0].pre_expr_ik, "the pin is solved offline again");
        }
    }

    #[test]
    fn pre_expr_ik_layer_wins_over_base_layers_in_any_order_and_additive_applies_on_top() {
        let skel = SkeletonMetrics::preset_average();
        let base_a = layer(1.0, false, vec![rot_override(SKEL_R_UPPER_ARM, Quat::from_rotation_x(0.9))]);
        let base_b = layer(1.0, false, vec![rot_override(SKEL_R_UPPER_ARM, Quat::from_rotation_z(-0.6))]);
        let pre = layer(1.0, false, vec![rot_override(SKEL_R_UPPER_ARM, Quat::from_rotation_y(0.5))]);
        let q_add = Quat::from_rotation_x(0.2);
        let add = layer(1.0, true, vec![rot_override(SKEL_R_UPPER_ARM, q_add)]);

        let ab = eval_stack(skel, &[base_a.clone(), base_b.clone()], Some(&pre), &[], [0.0; 3], &[], &[]);
        let ba = eval_stack(skel, &[base_b.clone(), base_a.clone()], Some(&pre), &[], [0.0; 3], &[], &[]);
        let expected = Quat::from_rotation_y(0.5);
        assert!(quat_close(get_rot(&ab, SKEL_R_UPPER_ARM), expected, 1e-5));
        assert!(quat_close(get_rot(&ba, SKEL_R_UPPER_ARM), expected, 1e-5));

        let with_add = eval_stack(skel, &[base_b, base_a], Some(&pre), &[add], [0.0; 3], &[], &[]);
        assert!(quat_close(get_rot(&with_add, SKEL_R_UPPER_ARM), expected * q_add, 1e-5));
    }

    #[test]
    fn pre_expr_ik_leg_retarget_lands_foot_where_canonical_solve_put_it() {
        for skel in [SkeletonMetrics::preset_5ft0(), SkeletonMetrics::preset_6ft5()] {
            let rest = eval_stack(skel, &[], None, &[], [0.0; 3], &[], &[]);
            let hip = get_pos(&rest, SKEL_L_THIGH);
            let thigh_len = hip.distance(get_pos(&rest, SKEL_L_CALF));
            let calf_len = get_pos(&rest, SKEL_L_CALF).distance(get_pos(&rest, SKEL_L_FOOT));

            // Canonical T-pose basis: each leg segment points along its local -Z.
            let q_thigh = Quat::from_rotation_x(-0.6) * Quat::from_rotation_y(0.15);
            let q_calf = Quat::from_rotation_x(1.0);
            let q_foot = Quat::from_rotation_x(-0.4);
            let knee = hip + q_thigh * Vec3::new(0.0, 0.0, -thigh_len);
            let ankle = knee + (q_thigh * q_calf) * Vec3::new(0.0, 0.0, -calf_len);
            let foot_rot = q_thigh * q_calf * q_foot;

            let canonical = vec![
                rot_override(SKEL_L_THIGH, q_thigh),
                rot_override(SKEL_L_CALF, q_calf),
                rot_override(SKEL_L_FOOT, q_foot),
            ];
            let mut mapped = canonical.clone();
            retarget_pre_expr_ik_overrides_to_default_biped(skel, &mut mapped);

            let pose = eval_stack(skel, &[], Some(&layer(1.0, false, mapped)), &[], [0.0; 3], &[], &[]);
            assert!(
                get_pos(&pose, SKEL_L_CALF).distance(knee) < 1e-3,
                "knee off by {} m",
                get_pos(&pose, SKEL_L_CALF).distance(knee)
            );
            assert!(
                get_pos(&pose, SKEL_L_FOOT).distance(ankle) < 1e-3,
                "foot off by {} m",
                get_pos(&pose, SKEL_L_FOOT).distance(ankle)
            );
            assert!(quat_close(get_rot(&pose, SKEL_L_FOOT), foot_rot, 1e-5));

            // Control: composing the canonical locals unmapped misses the solved foot.
            let unmapped =
                eval_stack(skel, &[], Some(&layer(1.0, false, canonical)), &[], [0.0; 3], &[], &[]);
            assert!(get_pos(&unmapped, SKEL_L_FOOT).distance(ankle) > 3e-3);
        }
    }
}
