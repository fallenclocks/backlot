//! Offline refinement of a retargeted Stage 1 arm against a posed partner.
//! Every trial runs the normal layer stack. No trial modifies the underlay,
//! alters the authored weights, or feeds a result back into the runner.
use crate::{
    body_proxy::{capsule_vs_ellipsoid, find_expected_contact, ActorBodyVolume, ExpectedContact},
    grip_clearance::ProbeGripClearance,
    ik::EffectorAlignMode,
    pose_eval::{
        evaluate_pose_layer_stack_into, PoseEvalScratch, PoseLayerStackInput, PoseOverrideLayer,
    },
};
use backlot_bridge::bones::{SKEL_L_HAND, SKEL_L_UPPER_ARM, SKEL_R_HAND, SKEL_R_UPPER_ARM};
use glam::{Quat, Vec3};

#[derive(Clone, Copy, Debug)]
struct Sample {
    chest: f32,
    entry: Option<f32>,
    miss: f32,
}

/// Return an adjusted layer in the evaluator's rest basis, or keep the original.
/// Target a free path, independently of the audit's pass/fail budgets. An
/// intentional hand/chest contact remains under the authored contact policy.
pub fn refine_blended_arm(
    input: &PoseLayerStackInput<'_>,
    hand_id: u16,
    partner: &ActorBodyVolume,
    expected: &[ExpectedContact],
    grip: Option<&ProbeGripClearance>,
) -> Option<PoseOverrideLayer> {
    let (upper, part) = match hand_id {
        SKEL_R_HAND => (SKEL_R_UPPER_ARM, "r_hand"),
        SKEL_L_HAND => (SKEL_L_UPPER_ARM, "l_hand"),
        _ => return None,
    };
    let layer = input.pre_expr_ik_layer?;
    if layer.additive
        || !layer.weight.is_finite()
        || layer.weight <= 0.0
        || input.actor == partner.actor
    {
        return None;
    }
    let allowed =
        find_expected_contact(expected, input.role, part, &partner.role, "chest").is_some();
    let mut effectors = input
        .effectors
        .iter()
        .filter(|e| e.source_bone_id == hand_id);
    let effector = effectors.next();
    if effectors.next().is_some()
        || effector.is_some_and(|e| e.align_mode != EffectorAlignMode::AlignNormal)
        || grip.is_some_and(|g| {
            g.source_bone_id != hand_id
                || !g.last_hand_entry_clearance_m.is_finite()
                || effector.is_none()
        })
    {
        return None;
    }
    let index = |id| {
        let mut indices = layer
            .overrides
            .iter()
            .enumerate()
            .filter(|(_, o)| o.bone_id == id);
        let (i, ov) = indices.next()?;
        (indices.next().is_none()
            && ov.weight.is_finite()
            && ov.weight > 0.0
            && ov.local_rotation.is_some())
        .then_some(i)
    };
    index(hand_id)?;
    let joint = index(upper)?;
    let q0 = Quat::from_array(layer.overrides[joint].local_rotation?);
    if !q0.is_normalized() {
        return None;
    }
    let mut scratch = PoseEvalScratch::default();
    let mut trial = layer.clone();
    let mut evaluate = |delta: Vec3| -> Option<Sample> {
        trial.overrides[joint].local_rotation = Some(if delta == Vec3::ZERO {
            q0.to_array()
        } else {
            (Quat::from_scaled_axis(delta) * q0).normalize().to_array()
        });
        let pose = evaluate_pose_layer_stack_into(
            &mut scratch,
            &PoseLayerStackInput {
                pre_expr_ik_layer: Some(&trial),
                facial_state: input.facial_state.clone(),
                ..*input
            },
        );
        let tf = pose.bones.iter().find(|(id, _)| *id == hand_id)?.1;
        let (p, q) = (tf.position_vec3(), tf.rotation_quat());
        let volume = ActorBodyVolume::from_rig_pose(&pose, input.skel);
        let capsule = if hand_id == SKEL_R_HAND {
            volume.r_hand
        } else {
            volume.l_hand
        };
        let chest = capsule_vs_ellipsoid(&capsule, &partner.chest).signed_distance_m;
        let entry = grip.and_then(|g| g.clearance_for_hand_pose(p, q));
        let miss = effector.map_or(0.0, |e| {
            (p + q * e.source_offset_local).distance(e.target_world)
        });
        (chest.is_finite() && miss.is_finite()).then_some(Sample { chest, entry, miss })
    };
    let initial = evaluate(Vec3::ZERO)?;
    // Estimate the local clearance gradient after slerp, FK and additive layers.
    // Shoulder-only swings preserve elbow flexion and the hand's local roll.
    let mut offset = Vec3::ZERO;
    let mut current = initial;
    let protect_grip = initial.entry.is_some();
    // Smoothstep has zero slope at both ends. Fade in the entry correction
    // over the last part of the reach, independent of the audit weight gate.
    let ease = |t: f32| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // A rounded hinge spreads the transition from free approach to
    // a seated grip across 22 mm of travel. Soften the onset of the
    // correction as well, without moving an already-clear hand.
    const TRANSITION_M: f32 = 0.022;
    const SEATED_REACH_M: f32 = 0.055;
    const ONSET_M: f32 = 0.015;
    let x = (initial.miss - SEATED_REACH_M).max(0.0);
    let h = x.min(TRANSITION_M);
    let residual = 0.90 * (x - h + h * h / (2.0 * TRANSITION_M));
    let approach_goal = initial.entry.map_or(0.0, |gap| {
        let depth = SURFACE_MARGIN_M - gap;
        let radius = ONSET_M.min(depth);
        let need = depth - residual;
        let correction = if need.abs() >= radius {
            need.max(0.0)
        } else {
            (need + radius).powi(2) / (4.0 * radius)
        };
        gap + correction
    });
    // At a grazing contact the clearance gradient can be nearly tangent
    // to the swing. Bound the angular correction by the initial depth so
    // a tiny overlap can't demand the entire rotation in one frame.
    let chest_cap = MAX_SWING_RAD * ease(-initial.chest / 0.021);
    // The offline preview can afford up to 13 stack evaluations. Limit the
    // change in the unblended local rotation to about eight degrees.
    const MAX_SWING_RAD: f32 = 0.14;
    const SURFACE_MARGIN_M: f32 = 0.0002;
    for _ in 0..3 {
        let chest = !allowed && current.chest < -1e-5;
        // The first swing can bring the grip within reach while its
        // approach goal still allows overlap. Fade out that allowance
        // only as the distance inside the seated reach exceeds the
        // original overshoot, to avoid a sudden second swing.
        let seated = ease((SEATED_REACH_M - current.miss - x) / TRANSITION_M);
        let entry_goal = approach_goal + seated * (SURFACE_MARGIN_M - approach_goal).max(0.0);
        let entry = current
            .entry
            .is_some_and(|gap| gap < 0.0 && gap < entry_goal);
        if !chest && !entry {
            break;
        }
        let distance = |s: Sample| if chest { Some(s.chest) } else { s.entry };
        let gap = distance(current)?;
        let mut gradient = Vec3::ZERO;
        let mut tracking = Vec3::ZERO;
        const EPS: f32 = 0.001;
        for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
            let probe = evaluate(offset + axis * EPS)?;
            gradient += axis * ((distance(probe)? - gap) / EPS);
            tracking += axis * ((probe.miss - current.miss) / EPS);
        }
        // Bias a conflicting step slightly toward better tracking and check
        // the recomposed result. Losing a measurement is never an improvement.
        if protect_grip && gradient.dot(tracking) > 0.0 {
            let normal = tracking.normalize_or_zero();
            gradient -= normal * (gradient.dot(normal) + 0.1 * gradient.length());
        }
        let goal = if chest { SURFACE_MARGIN_M } else { entry_goal };
        let step = gradient * ((goal - gap) / gradient.length_squared().max(1e-6));
        let cap = if chest { chest_cap } else { MAX_SWING_RAD };
        let proposal = (offset + step).clamp_length_max(cap);
        let candidate = evaluate(proposal)?;
        if distance(candidate)? <= gap
            || (initial.entry.is_some() && candidate.entry.is_none())
            || (protect_grip && candidate.miss > initial.miss)
            || (protect_grip && candidate.entry? < initial.entry?.min(0.0))
            || (!chest && !allowed && candidate.chest < 0.0)
        {
            break;
        }
        offset = proposal;
        current = candidate;
    }
    if offset == Vec3::ZERO {
        return None;
    }
    trial.overrides[joint].local_rotation =
        Some((Quat::from_scaled_axis(offset) * q0).normalize().to_array());
    Some(trial)
}

#[cfg(test)]
mod tests {
    use super::refine_blended_arm;
    use crate::{
        body_proxy::{capsule_vs_ellipsoid, ActorBodyVolume, ExpectedContact},
        manifest::PostureState,
        pose_eval::{
            evaluate_pose_layer_stack_into, PoseEvalScratch, PoseLayerStackInput, PoseOverrideLayer,
        },
    };
    use backlot_bridge::{
        bones::{SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM},
        BonePoseOverride, EntityHandle, SkeletonMetrics, TransformPod,
    };
    use glam::{Quat, Vec3};

    fn rotation(bone_id: u16, radians: f32, weight: f32) -> BonePoseOverride {
        BonePoseOverride {
            bone_id,
            local_rotation: Some(Quat::from_rotation_x(radians).to_array()),
            local_translation: None,
            local_scale: None,
            weight,
        }
    }

    fn assert_weights_unchanged(original_layer: &PoseOverrideLayer, corrected: &PoseOverrideLayer) {
        assert_eq!(corrected.weight, original_layer.weight);
        assert_eq!(corrected.additive, original_layer.additive);
        assert_eq!(corrected.overrides.len(), original_layer.overrides.len());
        for original in &original_layer.overrides {
            let applied = corrected
                .overrides
                .iter()
                .find(|o| o.bone_id == original.bone_id)
                .unwrap();
            assert_eq!(applied.weight, original.weight);
        }
    }

    fn arm_input<'a>(
        base: &'a PoseOverrideLayer,
        arm: &'a PoseOverrideLayer,
    ) -> PoseLayerStackInput<'a> {
        PoseLayerStackInput {
            role: "giver",
            actor: EntityHandle::new(1, 1),
            root: TransformPod::from_glam(Vec3::new(1.0, -0.5, 0.0), Quat::from_rotation_z(0.6)),
            skel: SkeletonMetrics::preset_average(),
            posture: PostureState::Standing,
            base_layers: std::slice::from_ref(base),
            pre_expr_ik_layer: Some(arm),
            additive_layers: &[],
            pelvis_offset_m: [0.0; 3],
            ik_pins: &[],
            effectors: &[],
            reactive_layers: &[],
            facial_state: Default::default(),
            facial_layers: &[],
        }
    }

    #[test]
    fn clear_endpoints_can_sweep_the_blended_hand_through_a_partner_chest() {
        // Both layers use the evaluator's rest basis. The authored shoulder
        // rotation matters even though the arm is written by Stage 1.
        let base = PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![rotation(SKEL_R_UPPER_ARM, -0.35, 1.0)],
        };
        let arm = |w| PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![
                rotation(SKEL_R_UPPER_ARM, -1.65, w),
                rotation(SKEL_R_FOREARM, 0.0, w),
                rotation(SKEL_R_HAND, 0.0, w),
            ],
        };
        let volume = |layer: &PoseOverrideLayer| {
            let input = arm_input(&base, layer);
            let pose = evaluate_pose_layer_stack_into(&mut PoseEvalScratch::default(), &input);
            ActorBodyVolume::from_rig_pose(&pose, input.skel)
        };
        let middle = arm(0.5);
        let mut partner = volume(&middle);
        let hand = partner.r_hand;
        let wrist = Vec3::from_array(hand.start);
        let end = Vec3::from_array(hand.end);
        // Place the chest beside the middle of the applied hand capsule.
        // Its anterior surface overlaps by 24 mm with an unambiguous normal.
        let toward_chest = (end - wrist).cross(Vec3::Z).normalize();
        partner.role = "receiver".into();
        partner.actor = EntityHandle::new(2, 1);
        partner.chest.rotation = Quat::from_rotation_arc(Vec3::Y, toward_chest).to_array();
        partner.chest.center = (wrist.lerp(end, 0.5)
            + toward_chest * (partner.chest.radii[1] + hand.radius - 0.024))
            .to_array();

        let contact =
            |layer: &PoseOverrideLayer| capsule_vs_ellipsoid(&volume(layer).r_hand, &partner.chest);
        // A tiny nonzero weight keeps the end bone owned by Stage 1.
        for endpoint in [arm(0.001), arm(1.0)] {
            assert!(contact(&endpoint).signed_distance_m > 0.0);
            let input = arm_input(&base, &endpoint);
            assert!(refine_blended_arm(&input, SKEL_R_HAND, &partner, &[], None).is_none());
        }
        let before = contact(&middle).penetration_mm;
        assert!(
            before > 15.0,
            "expected a mid-blend collision, got {before} mm"
        );
        let input = arm_input(&base, &middle);
        let allowed = ExpectedContact {
            role_a: partner.role.clone(),
            part_a: "chest".into(),
            role_b: input.role.into(),
            part_b: "r_hand".into(),
            max_squish_mm: 45.0,
            allow_overlap: true,
            reason: "intentional contact".into(),
        };
        assert!(refine_blended_arm(&input, SKEL_R_HAND, &partner, &[allowed], None).is_none());

        let corrected = refine_blended_arm(&input, SKEL_R_HAND, &partner, &[], None)
            .expect("unexpected hand contact should be corrected");
        assert_weights_unchanged(&middle, &corrected);
        let after = contact(&corrected).penetration_mm;
        assert!(after <= 15.0, "penetration was {before} mm, now {after} mm");

        // The showcase loops at contact. Sweep the synthetic arm out again
        // so decreasing weights also exercise the same collision constraint.
        let sample = |i: u32| {
            let original = arm((i as f32 / 100.0).max(0.001));
            let input = arm_input(&base, &original);
            let adjusted = refine_blended_arm(&input, SKEL_R_HAND, &partner, &[], None)
                .unwrap_or_else(|| original.clone());
            assert_weights_unchanged(&original, &adjusted);
            assert!(contact(&adjusted).penetration_mm <= 15.0, "sample {i}");
            volume(&adjusted).r_hand.start
        };
        let approach: Vec<_> = (0..=100).map(sample).collect();
        let mut release: Vec<_> = (0..=100).rev().map(sample).collect();
        release.reverse();
        assert_eq!(approach, release);
    }

    #[test]
    fn applied_entry_clearance_improves_without_losing_grip_tracking() {
        use crate::{
            grasp::{plan_grasp_for_insertion, GraspRequest, InsertionClearanceDemand},
            grip_clearance::ProbeGripClearance,
            ik::{EffectorAlignMode, EffectorTarget},
            subtle_contact::HandSide,
        };
        use backlot_bridge::{GraspArchetype, PropGeometry};

        let plan = plan_grasp_for_insertion(
            &GraspRequest {
                side: HandSide::Right,
                archetype: GraspArchetype::CylinderWrap,
                prop: PropGeometry::from_min_max(
                    "rod",
                    1,
                    [-0.012, -0.012, 0.0],
                    [0.012, 0.012, 0.3],
                ),
                hand_scale: 1.0,
                grip_pressure: 0.78,
                has_four_phalanx_fingers: true,
            },
            None,
            &[],
            None,
            Some(0.42),
            None,
            InsertionClearanceDemand {
                min_depth_m: 0.0,
                max_depth_m: 0.035,
                standoff_m: 0.015,
            },
        );
        let mut grip = ProbeGripClearance::from_plan(&plan, false, [0.0; 8]);
        // One wrist sphere isolates position from free roll about the probe axis.
        let radius = 0.018;
        grip.hand.surface_point_count = 1;
        grip.hand.surface_points_in_hand_m[0] = [0.0, 0.0, 0.0, radius];
        let base = PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![rotation(SKEL_R_UPPER_ARM, -0.35, 1.0)],
        };
        let arm = PoseOverrideLayer {
            additive: false,
            weight: 1.0,
            overrides: vec![
                rotation(SKEL_R_UPPER_ARM, -1.2, 0.94),
                rotation(SKEL_R_FOREARM, 0.0, 0.94),
                rotation(SKEL_R_HAND, 0.0, 0.94),
            ],
        };
        let mut distant = arm_input(&base, &arm);
        distant.actor = EntityHandle::new(2, 1);
        distant.role = "receiver";
        distant.root = TransformPod::from_glam(Vec3::X * 5.0, Quat::IDENTITY);
        let partner = ActorBodyVolume::from_rig_pose(
            &evaluate_pose_layer_stack_into(&mut PoseEvalScratch::default(), &distant),
            distant.skel,
        );
        let wrist = |input: &PoseLayerStackInput<'_>| {
            evaluate_pose_layer_stack_into(&mut PoseEvalScratch::default(), input)
                .bones
                .into_iter()
                .find(|(id, _)| *id == SKEL_R_HAND)
                .unwrap()
                .1
        };
        let initial = wrist(&arm_input(&base, &arm));
        let inward = initial.rotation_quat() * Vec3::Y;
        let entry = initial.position_vec3() + inward * (radius - 0.002);
        let target = initial.position_vec3() - inward * 0.010;
        grip.record_clearance(SKEL_R_HAND, target, initial.rotation_quat(), entry, inward);
        assert!(grip.last_hand_entry_clearance_m > 0.0);
        let effector = EffectorTarget {
            source_bone_id: SKEL_R_HAND,
            source_offset_local: Vec3::ZERO,
            source_rot_local: Quat::IDENTITY,
            target_world: target,
            target_rot: Some(initial.rotation_quat()),
            position_weight: 0.94,
            orientation_weight: 0.94,
            align_mode: EffectorAlignMode::AlignNormal,
        };
        let mut input = arm_input(&base, &arm);
        input.effectors = std::slice::from_ref(&effector);
        let before = wrist(&input).position_vec3();
        let gap = |p: Vec3| (entry - p).dot(inward) - radius;
        assert!((gap(before) + 0.002).abs() < 1e-6);
        let corrected = refine_blended_arm(&input, SKEL_R_HAND, &partner, &[], Some(&grip))
            .expect("the planned grip clears, but the applied wrist crosses the plane");
        assert_weights_unchanged(&arm, &corrected);
        let after = wrist(&PoseLayerStackInput {
            pre_expr_ik_layer: Some(&corrected),
            ..input
        });
        let p = after.position_vec3();
        assert!(gap(p) >= 0.0, "applied gap {} mm", gap(p) * 1000.0);
        assert!(
            grip.clearance_for_hand_pose(p, after.rotation_quat())
                .unwrap()
                >= 0.0
        );
        assert!(p.distance(target) <= before.distance(target));
    }
}
