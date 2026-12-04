//! Generic rig topology profile and arbitrary-topology Forward Kinematics solver.
//!
//! Supports `rage9_biped_v1` as well as custom non-biped rigs (quadrupeds, creatures,
//! articulated props, vehicles) in `z_up_rh` (`-Y` forward, `+Z` up, `+X` left, `-X` right).

use std::collections::BTreeMap;

use backlot_bridge::bones::{
    default_biped_local_bones, BIPED_V1_PARENTS, SKEL_HEAD, SKEL_L_FOOT, SKEL_L_HAND, SKEL_PELVIS,
    SKEL_R_FOOT, SKEL_R_HAND,
};
use backlot_bridge::types::{BonePoseOverride, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};

/// Generic rig topology descriptor for FK, inertialization, and pose matching.
#[derive(Debug, Clone, PartialEq)]
pub struct RigProfile {
    pub id: String,
    pub root_bone_id: u16,
    pub bone_ids: Vec<u16>,
    pub parent_indices: Vec<i16>,
    pub feature_bone_ids: Vec<u16>,
    pub rest_local_bones: Vec<(u16, TransformPod)>,
}

impl RigProfile {
    /// Construct the canonical 22-bone `rage9_biped_v1` profile scaled by `skel`.
    pub fn biped_v1(skel: SkeletonMetrics) -> Self {
        let mut bone_ids = Vec::with_capacity(BIPED_V1_PARENTS.len());
        let mut parent_indices = Vec::with_capacity(BIPED_V1_PARENTS.len());

        for &(bone_id, parent_id) in BIPED_V1_PARENTS.iter() {
            bone_ids.push(bone_id);
            let p_idx = parent_id
                .and_then(|pid| BIPED_V1_PARENTS.iter().position(|&(id, _)| id == pid))
                .map_or(-1, |idx| idx as i16);
            parent_indices.push(p_idx);
        }

        Self {
            id: "biped_v1".to_string(),
            root_bone_id: SKEL_PELVIS,
            bone_ids,
            parent_indices,
            feature_bone_ids: vec![SKEL_L_HAND, SKEL_R_HAND, SKEL_L_FOOT, SKEL_R_FOOT, SKEL_HEAD],
            rest_local_bones: default_biped_local_bones(skel),
        }
    }

    /// Construct a custom rig profile for any non-biped topology.
    pub fn custom(
        id: impl Into<String>,
        root_bone_id: u16,
        bone_ids: Vec<u16>,
        parent_indices: Vec<i16>,
        feature_bone_ids: Vec<u16>,
        rest_local_bones: Vec<(u16, TransformPod)>,
    ) -> Self {
        Self {
            id: id.into(),
            root_bone_id,
            bone_ids,
            parent_indices,
            feature_bone_ids,
            rest_local_bones,
        }
    }

    /// Look up the slot index of `bone_id` in `self.bone_ids`.
    pub fn bone_index(&self, bone_id: u16) -> Option<usize> {
        self.bone_ids.iter().position(|&id| id == bone_id)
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
    if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Unvisited,
    Visiting,
    Done,
}

#[allow(clippy::too_many_arguments)]
fn resolve_world_bone(
    idx: usize,
    parent_indices: &[i16],
    local_pos: &[Vec3],
    local_rot: &[Quat],
    root_pos: Vec3,
    root_rot: Quat,
    state: &mut [VisitState],
    world_pos: &mut [Vec3],
    world_rot: &mut [Quat],
) {
    if state[idx] == VisitState::Done {
        return;
    }
    if state[idx] == VisitState::Visiting {
        // Cycle guard: fall back to root-relative transform.
        world_pos[idx] = sanitize_vec3(root_pos + root_rot * local_pos[idx]);
        world_rot[idx] = sanitize_quat(root_rot * local_rot[idx]);
        state[idx] = VisitState::Done;
        return;
    }

    state[idx] = VisitState::Visiting;
    let p_idx = parent_indices.get(idx).copied().unwrap_or(-1);
    let (p_pos, p_rot) = if p_idx >= 0 {
        let pi = p_idx as usize;
        if pi < local_pos.len() && pi != idx && state[pi] != VisitState::Visiting {
            resolve_world_bone(
                pi,
                parent_indices,
                local_pos,
                local_rot,
                root_pos,
                root_rot,
                state,
                world_pos,
                world_rot,
            );
            (world_pos[pi], world_rot[pi])
        } else {
            (root_pos, root_rot)
        }
    } else {
        (root_pos, root_rot)
    };

    world_pos[idx] = sanitize_vec3(p_pos + p_rot * local_pos[idx]);
    world_rot[idx] = sanitize_quat(p_rot * local_rot[idx]);
    state[idx] = VisitState::Done;
}

/// Compute world-space `TransformPod`s via Forward Kinematics for any [`RigProfile`]
/// across an ordered slice of `(overrides, additive, blend_weight)` layers.
pub fn solve_fk_with_profile(
    root: TransformPod,
    profile: &RigProfile,
    layers: &[(&[BonePoseOverride], bool, f32)],
) -> Vec<(u16, TransformPod)> {
    let n = profile.bone_ids.len();
    if n == 0 {
        return Vec::new();
    }

    let mut index_map = BTreeMap::new();
    for (idx, &bone_id) in profile.bone_ids.iter().enumerate() {
        index_map.insert(bone_id, idx);
    }

    let mut rest_map = BTreeMap::new();
    for &(bone_id, tf) in &profile.rest_local_bones {
        rest_map.insert(bone_id, tf);
    }

    let mut local_pos = Vec::with_capacity(n);
    let mut local_rot = Vec::with_capacity(n);
    for (idx, &bone_id) in profile.bone_ids.iter().enumerate() {
        let rest_tf = rest_map
            .get(&bone_id)
            .copied()
            .or_else(|| profile.rest_local_bones.get(idx).map(|&(_, tf)| tf))
            .unwrap_or(TransformPod::IDENTITY);
        local_pos.push(sanitize_vec3(rest_tf.position_vec3()));
        local_rot.push(sanitize_quat(rest_tf.rotation_quat()));
    }

    for &(overrides, additive, blend_weight) in layers {
        let global_w = if blend_weight.is_finite() {
            blend_weight.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if global_w <= 0.0 || overrides.is_empty() {
            continue;
        }
        for ov in overrides {
            let Some(&idx) = index_map.get(&ov.bone_id) else {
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
            if let Some(t) = ov.local_translation {
                let tv = Vec3::from_array(t);
                if tv.is_finite() {
                    if additive {
                        local_pos[idx] = sanitize_vec3(local_pos[idx] + tv * w);
                    } else {
                        local_pos[idx] = sanitize_vec3(local_pos[idx].lerp(tv, w));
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
                        let delta = Quat::IDENTITY.slerp(qn, w).normalize();
                        local_rot[idx] = sanitize_quat(local_rot[idx] * delta);
                    } else {
                        if local_rot[idx].dot(qn) < 0.0 {
                            qn = -qn;
                        }
                        local_rot[idx] = sanitize_quat(local_rot[idx].slerp(qn, w));
                    }
                }
            }
        }
    }

    let root_pos = sanitize_vec3(root.position_vec3());
    let root_rot = sanitize_quat(root.rotation_quat());

    let mut state = vec![VisitState::Unvisited; n];
    let mut world_pos = vec![Vec3::ZERO; n];
    let mut world_rot = vec![Quat::IDENTITY; n];

    for i in 0..n {
        resolve_world_bone(
            i,
            &profile.parent_indices,
            &local_pos,
            &local_rot,
            root_pos,
            root_rot,
            &mut state,
            &mut world_pos,
            &mut world_rot,
        );
    }

    profile
        .bone_ids
        .iter()
        .enumerate()
        .map(|(i, &bone_id)| (bone_id, TransformPod::from_glam(world_pos[i], world_rot[i])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::bones::{solve_fk_world_bones_layered, SKEL_SPINE2};
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn biped_v1_profile_matches_layered_fk_solver() {
        let skel = SkeletonMetrics::preset_average();
        let profile = RigProfile::biped_v1(skel);
        assert_eq!(profile.id, "biped_v1");
        assert_eq!(profile.root_bone_id, SKEL_PELVIS);
        assert_eq!(
            profile.feature_bone_ids,
            vec![SKEL_L_HAND, SKEL_R_HAND, SKEL_L_FOOT, SKEL_R_FOOT, SKEL_HEAD]
        );

        let root = TransformPod::from_glam(
            Vec3::new(1.5, -2.0, 0.25),
            Quat::from_rotation_z(0.6),
        );
        let base = [BonePoseOverride {
            bone_id: SKEL_SPINE2,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_x(0.25).to_array()),
            local_scale: None,
            weight: 1.0,
        }];
        let add = [BonePoseOverride {
            bone_id: SKEL_HEAD,
            local_translation: Some([0.0, -0.02, 0.01]),
            local_rotation: Some(Quat::from_rotation_z(-0.3).to_array()),
            local_scale: None,
            weight: 0.5,
        }];
        let layers: [(&[BonePoseOverride], bool, f32); 2] = [(&base, false, 1.0), (&add, true, 0.8)];

        let expected = solve_fk_world_bones_layered(root, skel, &layers);
        let actual = solve_fk_with_profile(root, &profile, &layers);

        assert_eq!(actual.len(), expected.len());
        for ((bid_a, tf_a), (bid_e, tf_e)) in actual.iter().zip(expected.iter()) {
            assert_eq!(bid_a, bid_e);
            let dp = (tf_a.position_vec3() - tf_e.position_vec3()).length();
            assert!(dp < 1e-5, "bone {bid_a} position mismatch: {dp}");
            let dot = tf_a.rotation_quat().dot(tf_e.rotation_quat()).abs();
            assert!(dot > 1.0 - 1e-5, "bone {bid_a} rotation mismatch: dot={dot}");
        }
    }

    #[test]
    fn four_bone_creature_tail_spine_fk_propagation() {
        // 4-bone creature chain: 100 (pelvis/root) -> 101 (tail_0) -> 102 (tail_1) -> 103 (tail_tip)
        let profile = RigProfile::custom(
            "quadruped_tail_4",
            100,
            vec![100, 101, 102, 103],
            vec![-1, 0, 1, 2],
            vec![102, 103],
            vec![
                (100, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.9), Quat::IDENTITY)),
                (101, TransformPod::from_glam(Vec3::new(0.0, 0.3, 0.0), Quat::IDENTITY)),
                (102, TransformPod::from_glam(Vec3::new(0.0, 0.25, 0.0), Quat::IDENTITY)),
                (103, TransformPod::from_glam(Vec3::new(0.0, 0.20, 0.0), Quat::IDENTITY)),
            ],
        );

        let root = TransformPod::from_glam(Vec3::new(2.0, 0.0, 0.0), Quat::IDENTITY);
        // Bend tail_0 upward by +90 deg around +X: +Y local axis rotates to +Z.
        let ov = [BonePoseOverride {
            bone_id: 101,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_x(FRAC_PI_2).to_array()),
            local_scale: None,
            weight: 1.0,
        }];
        let world = solve_fk_with_profile(root, &profile, &[(&ov, false, 1.0)]);
        assert_eq!(world.len(), 4);

        let p100 = world[0].1.position_vec3();
        let p101 = world[1].1.position_vec3();
        let p102 = world[2].1.position_vec3();
        let p103 = world[3].1.position_vec3();

        assert!((p100 - Vec3::new(2.0, 0.0, 0.9)).length() < 1e-5);
        assert!((p101 - Vec3::new(2.0, 0.3, 0.9)).length() < 1e-5);
        assert!((p102 - Vec3::new(2.0, 0.3, 1.15)).length() < 1e-5);
        assert!((p103 - Vec3::new(2.0, 0.3, 1.35)).length() < 1e-5);
    }

    #[test]
    fn three_bone_articulated_prop_fk_and_guards() {
        // Out-of-order parent indices: 502 (arm) -> parent 501 (hinge) -> parent 500 (base)
        let profile = RigProfile::custom(
            "articulated_lamp_3",
            500,
            vec![502, 500, 501],
            vec![2, -1, 1],
            vec![502],
            vec![
                (500, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.5), Quat::IDENTITY)),
                (501, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.4), Quat::IDENTITY)),
                (502, TransformPod::from_glam(Vec3::new(0.0, -0.3, 0.0), Quat::IDENTITY)),
            ],
        );

        let ov = [BonePoseOverride {
            bone_id: 501,
            local_translation: None,
            local_rotation: Some(Quat::from_rotation_z(FRAC_PI_2).to_array()),
            local_scale: None,
            weight: 1.0,
        }];
        let world = solve_fk_with_profile(TransformPod::IDENTITY, &profile, &[(&ov, false, 1.0)]);
        assert_eq!(world.len(), 3);
        let tip = world[0].1.position_vec3();
        // Rotating -Y by +90 deg around +Z maps (0, -0.3, 0) -> (+0.3, 0, 0) at z = 0.5 + 0.4 = 0.9.
        assert!((tip - Vec3::new(0.3, 0.0, 0.9)).length() < 1e-5, "got {tip:?}");

        // NaN layer weights / translations must remain finite.
        let bad_ov = [BonePoseOverride {
            bone_id: 501,
            local_translation: Some([f32::NAN, 0.0, 0.0]),
            local_rotation: Some([f32::NAN, 0.0, 0.0, 1.0]),
            local_scale: None,
            weight: f32::INFINITY,
        }];
        let safe = solve_fk_with_profile(TransformPod::IDENTITY, &profile, &[(&bad_ov, false, f32::NAN)]);
        for (_, tf) in safe {
            assert!(tf.position_vec3().is_finite());
            assert!(tf.rotation_quat().is_finite());
        }
    }
}
