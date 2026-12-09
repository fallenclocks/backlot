//! Comprehensive biomechanical integration test suite for Backlot's corridor & soft-tissue
//! penetration physics stack across RAGE 8 / RAGE 9 / custom rigs.

use std::collections::BTreeMap;
use std::f32::consts::{PI, TAU};
use std::path::Path;

use backlot_bridge::{
    bones::{
        default_biped_bones, solve_fk_world_bones_layered, SKEL_HEAD, SKEL_L_HAND, SKEL_NECK_1,
        SKEL_PELVIS, SKEL_R_HAND, SKEL_SPINE0, SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
    },
    hash_canonical_str, joaat, resolve_bone_id, AnatomyIdentityKey, AttachedPropSnapshot,
    BonePoseOverride, EntityHandle, GameBridge, InternedId, MockBridge, SceneCommand,
    SkeletonMetrics, StampedCommand, TickId, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    classify_corridor_body_region, evaluate_deform_vertex_cpu, evaluate_deform_vertex_cpu_filtered,
    lint_manifest, load_packs_from_dir, parse_body_profile_toml, parse_manifest_toml,
    sample_corridor_hermite_spline_at_depth, select_best_corridor, solve_corridor_contact_extended,
    solve_multi_chain_ik, ActorContextView, ActorSpringBoneRuntime, BclipFlags, BclipLibrary,
    BodySwapDecision, BodySwapFallbackReason, BodySwapSlot, ChainProbeGeometry,
    ContactDriverChannel, ContactDriverRuntime, ContactDriverSpec, ContactDriverTargetSpec,
    CoreMeter, CorridorBiomechanics, CorridorBodyRegion, CorridorCandidate,
    CorridorConeHysteresisConfig, CorridorContactTelemetry, CorridorExtendedOptions,
    CorridorGeometry, CorridorHysteresisState, CorridorSelectionConfig, CorridorSolveInput,
    DeformPrimitiveKind, DepthWaypoint, EffectorAlignMode, EffectorTarget, GarmentSlot,
    GarmentState, HandGripConformingConfig, LintSeverity, ManifestManager, MultiChainIkConfig,
    OriginalSlotSnapshot, RelMetric, ScenePhase, SceneRunner, SpringBoneSpec, WillingnessResult,
    DEFORM_FLAG_MICRO_SURFACE_ONLY, DEFORM_REGION_HEAD_FACE, DEFORM_REGION_PELVIS_LOWER,
};
use glam::{Quat, Vec3};

#[derive(Debug)]
struct TestActorCtx;

impl ActorContextView for TestActorCtx {
    fn tick(&self) -> TickId {
        1
    }

    fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
        Some(0.6)
    }

    fn custom_meter(&self, _: EntityHandle, _: InternedId) -> Option<f32> {
        None
    }

    fn has_status_tag(&self, _: EntityHandle, _: InternedId) -> bool {
        false
    }

    fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
        0.5
    }

    fn evaluate_willingness(
        &self,
        _: EntityHandle,
        _: &[EntityHandle],
        _: &[InternedId],
    ) -> WillingnessResult {
        WillingnessResult {
            accepted: true,
            score: 1.0,
            reason_tag: 0,
        }
    }
}

fn stamp(tick: u64, cmds: &[SceneCommand]) -> Vec<StampedCommand> {
    cmds.iter()
        .cloned()
        .map(|command| StampedCommand {
            issued_tick: tick,
            command,
        })
        .collect()
}

fn bone_tf(bones: &[(u16, TransformPod)], bone_id: u16) -> TransformPod {
    bones
        .iter()
        .find_map(|&(id, tf)| (id == bone_id).then_some(tf))
        .unwrap_or_else(|| panic!("missing bone id {bone_id}"))
}

fn quat_angle_deg(q: [f32; 4]) -> f32 {
    Quat::from_array(q)
        .normalize()
        .angle_between(Quat::IDENTITY)
        .to_degrees()
}

fn assert_vec3_finite(v: Vec3, label: &str) {
    assert!(v.is_finite(), "{label} must be finite, got {v:?}");
}

fn assert_quat_finite(q: Quat, label: &str) {
    assert!(q.is_finite(), "{label} must be finite, got {q:?}");
}

fn assert_telemetry_finite(t: &CorridorContactTelemetry, ctx: &str) {
    assert!(t.depth_m.is_finite(), "{ctx}: depth_m non-finite");
    assert!(
        t.normalized_depth.is_finite(),
        "{ctx}: normalized_depth non-finite"
    );
    assert!(
        t.radial_offset_m[0].is_finite() && t.radial_offset_m[1].is_finite(),
        "{ctx}: radial_offset_m non-finite"
    );
    assert!(
        t.radial_strain.is_finite(),
        "{ctx}: radial_strain non-finite"
    );
    assert!(
        t.axial_velocity_mps.is_finite(),
        "{ctx}: axial_velocity_mps non-finite"
    );
    assert!(
        t.effective_probe_radius_m.is_finite(),
        "{ctx}: effective_probe_radius_m non-finite"
    );
    assert!(
        t.anticipated_radial_strain.is_finite(),
        "{ctx}: anticipated_radial_strain non-finite"
    );
    assert!(
        t.smoothed_axial_vel_mps.is_finite(),
        "{ctx}: smoothed_axial_vel_mps non-finite"
    );
    assert!(
        t.stroke_drag_m.is_finite(),
        "{ctx}: stroke_drag_m non-finite"
    );
    assert!(
        t.follow_through_m.is_finite(),
        "{ctx}: follow_through_m non-finite"
    );
    assert!(
        t.rub_intensity.is_finite(),
        "{ctx}: rub_intensity non-finite"
    );
    assert!(
        t.impact_impulse.is_finite(),
        "{ctx}: impact_impulse non-finite"
    );
    assert!(
        t.deep_bulge_factor.is_finite(),
        "{ctx}: deep_bulge_factor non-finite"
    );
}

fn assert_override_finite(ov: &BonePoseOverride, ctx: &str) {
    assert!(ov.weight.is_finite(), "{ctx}: override weight non-finite");
    if let Some(t) = ov.local_translation {
        assert!(
            t.iter().all(|x| x.is_finite()),
            "{ctx}: local_translation non-finite: {t:?}"
        );
    }
    if let Some(r) = ov.local_rotation {
        assert!(
            r.iter().all(|x| x.is_finite()),
            "{ctx}: local_rotation non-finite: {r:?}"
        );
    }
    if let Some(s) = ov.local_scale {
        assert!(
            s.iter().all(|x| x.is_finite()),
            "{ctx}: local_scale non-finite: {s:?}"
        );
    }
}

/// Deterministic Xorshift64 PRNG for repeatable adversarial fuzzing.
struct XorShift64(u64);

impl XorShift64 {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn next_f32(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / ((1u64 << 24) as f32)
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

/// Resolve a 3-bone chain into corridor-local `DepthWaypoint`s using the exact same
/// bone-to-corridor projection employed by `SceneRunner`.
fn resolve_bone_anchored_waypoints(
    bones: &[(u16, TransformPod)],
    corridor_world: TransformPod,
    specs: &[(u16, &str, Vec3, f32, f32)],
) -> Vec<DepthWaypoint> {
    let corridor_pos = corridor_world.position_vec3();
    let corridor_inv_rot = corridor_world.rotation_quat().inverse();
    specs
        .iter()
        .map(|&(bone_id, bone_name, local_off, radius_m, corner_smoothing)| {
            let tf = bone_tf(bones, bone_id);
            let wp_world = tf.position_vec3() + tf.rotation_quat() * local_off;
            let wp_local = corridor_inv_rot * (wp_world - corridor_pos);
            DepthWaypoint {
                depth_m: wp_local.y.max(0.0),
                bone: Some(bone_name.to_string()),
                offset_local: wp_local.to_array(),
                tangent_local: None,
                radius_m: Some(radius_m),
                corner_smoothing: Some(corner_smoothing),
                pre_resolved_corridor_local: true,
            }
        })
        .collect()
}

// ============================================================================
// Test 1: Bone-anchored multi-waypoint curved corridor tracking moving spine
// ============================================================================
#[test]
fn bone_anchored_multi_waypoint_tunnel_tracks_moving_spine_without_double_depth() {
    let skel = SkeletonMetrics::preset_average();
    let upright_bones = default_biped_bones(TransformPod::IDENTITY, skel);

    // Flex the spine & neck forward/laterally via FK so both upper (Head->Neck->Spine2)
    // and lower (Pelvis->Spine0->Spine1) bone chains move nonlinearly in 3D world space.
    let flex_overrides = [
        BonePoseOverride {
            bone_id: SKEL_SPINE0,
            local_translation: None,
            local_rotation: Some(
                (Quat::from_rotation_x(16.0_f32.to_radians())
                    * Quat::from_rotation_z(8.0_f32.to_radians()))
                .normalize()
                .to_array(),
            ),
            local_scale: None,
            weight: 1.0,
        },
        BonePoseOverride {
            bone_id: SKEL_SPINE1,
            local_translation: None,
            local_rotation: Some(
                Quat::from_rotation_x(14.0_f32.to_radians())
                    .normalize()
                    .to_array(),
            ),
            local_scale: None,
            weight: 1.0,
        },
        BonePoseOverride {
            bone_id: SKEL_SPINE2,
            local_translation: None,
            local_rotation: Some(
                (Quat::from_rotation_x(-12.0_f32.to_radians())
                    * Quat::from_rotation_z(-10.0_f32.to_radians()))
                .normalize()
                .to_array(),
            ),
            local_scale: None,
            weight: 1.0,
        },
        BonePoseOverride {
            bone_id: SKEL_NECK_1,
            local_translation: None,
            local_rotation: Some(
                Quat::from_rotation_x(-18.0_f32.to_radians())
                    .normalize()
                    .to_array(),
            ),
            local_scale: None,
            weight: 1.0,
        },
    ];
    let flexed_bones = solve_fk_world_bones_layered(
        TransformPod::IDENTITY,
        skel,
        &[(&flex_overrides, true, 1.0)],
    );

    // 1A. Upper corridor: SKEL_Head -> SKEL_Neck_1 -> SKEL_Spine2
    let make_upper_corridor = |bones: &[(u16, TransformPod)]| {
        let head = bone_tf(bones, SKEL_HEAD);
        let entry_pos = head.position_vec3() + head.rotation_quat() * Vec3::new(0.0, -0.10, 0.02);
        // Pitch inward axis (+Y) downward by 42 deg so Head -> Neck -> Spine2 progress along +Y.
        let entry_rot = (head.rotation_quat() * Quat::from_rotation_x(-42.0_f32.to_radians())).normalize();
        let corridor_world = TransformPod::from_glam(entry_pos, entry_rot);
        let wps = resolve_bone_anchored_waypoints(
            bones,
            corridor_world,
            &[
                (SKEL_HEAD, "SKEL_Head", Vec3::new(0.0, -0.02, 0.01), 0.026, 1.0),
                (SKEL_NECK_1, "SKEL_Neck_1", Vec3::new(0.0, 0.01, 0.0), 0.020, 1.0),
                (SKEL_SPINE2, "SKEL_Spine2", Vec3::new(0.0, 0.02, 0.0), 0.030, 1.0),
            ],
        );
        (corridor_world, wps)
    };

    // 1B. Lower corridor: SKEL_Pelvis -> SKEL_Spine0 -> SKEL_Spine1
    let make_lower_corridor = |bones: &[(u16, TransformPod)]| {
        let pelvis = bone_tf(bones, SKEL_PELVIS);
        let entry_pos =
            pelvis.position_vec3() + pelvis.rotation_quat() * Vec3::new(0.0, -0.09, -0.04);
        // Pitch inward axis (+Y) upward by 48 deg so Pelvis -> Spine0 -> Spine1 progress along +Y.
        let entry_rot =
            (pelvis.rotation_quat() * Quat::from_rotation_x(48.0_f32.to_radians())).normalize();
        let corridor_world = TransformPod::from_glam(entry_pos, entry_rot);
        let wps = resolve_bone_anchored_waypoints(
            bones,
            corridor_world,
            &[
                (SKEL_PELVIS, "SKEL_Pelvis", Vec3::new(0.0, -0.01, 0.0), 0.022, 1.0),
                (SKEL_SPINE0, "SKEL_Spine0", Vec3::new(0.0, 0.02, 0.0), 0.032, 1.0),
                (SKEL_SPINE1, "SKEL_Spine1", Vec3::new(0.0, 0.03, 0.0), 0.024, 1.0),
            ],
        );
        (corridor_world, wps)
    };

    let (_u_tf0, upper_upright) = make_upper_corridor(&upright_bones);
    let (_u_tf1, upper_flexed) = make_upper_corridor(&flexed_bones);
    let (_l_tf0, lower_upright) = make_lower_corridor(&upright_bones);
    let (_l_tf1, lower_flexed) = make_lower_corridor(&flexed_bones);

    // Verify strictly increasing knot depths and exact interpolation (NO double-depth bug!).
    for (label, wps) in [
        ("upper_upright", &upper_upright),
        ("upper_flexed", &upper_flexed),
        ("lower_upright", &lower_upright),
        ("lower_flexed", &lower_flexed),
    ] {
        assert!(
            wps[0].depth_m < wps[1].depth_m && wps[1].depth_m < wps[2].depth_m,
            "{label}: waypoints must strictly advance in depth: {:?}",
            wps.iter().map(|w| w.depth_m).collect::<Vec<_>>()
        );
        let max_d = wps[2].depth_m;
        for (idx, wp) in wps.iter().enumerate() {
            let (sampled_pos, sampled_tan) =
                sample_corridor_hermite_spline_at_depth(wps, [0.0, 0.0], max_d, wp.depth_m);
            let expected = Vec3::from_array(wp.offset_local);
            assert!(
                (sampled_pos - expected).length() < 1e-4,
                "{label}[{idx}]: pre_resolved_corridor_local=true must hit exact resolved coordinate {expected:?} without double-depth, got {sampled_pos:?}"
            );
            assert!(
                (sampled_tan.length() - 1.0).abs() < 1e-4,
                "{label}[{idx}]: spline tangent must be unit length"
            );
        }
    }

    // Verify spine flex physically shifts the resolved deep tunnel path on both chains.
    let upper_delta = (Vec3::from_array(upper_flexed[2].offset_local)
        - Vec3::from_array(upper_upright[2].offset_local))
    .length();
    let lower_delta = (Vec3::from_array(lower_flexed[2].offset_local)
        - Vec3::from_array(lower_upright[2].offset_local))
    .length();
    assert!(
        upper_delta > 0.015,
        "flexing spine/neck must visibly move upper tunnel waypoint, got delta={upper_delta:.4}m"
    );
    assert!(
        lower_delta > 0.010,
        "flexing lower spine must visibly move lower tunnel waypoint, got delta={lower_delta:.4}m"
    );

    // Confirm what the legacy non-pre-resolved path would do (depth + offset.y) vs pre_resolved.
    let mut non_pre = upper_upright.clone();
    for wp in &mut non_pre {
        wp.pre_resolved_corridor_local = false;
    }
    let (pre_pos, _) = sample_corridor_hermite_spline_at_depth(
        &upper_upright,
        [0.0, 0.0],
        upper_upright[2].depth_m,
        upper_upright[2].depth_m,
    );
    let (legacy_pos, _) = sample_corridor_hermite_spline_at_depth(
        &non_pre,
        [0.0, 0.0],
        non_pre[2].depth_m,
        non_pre[2].depth_m,
    );
    assert!(
        (legacy_pos.y - pre_pos.y - upper_upright[2].depth_m).abs() < 1e-4,
        "pre_resolved_corridor_local=true must eliminate the exact +depth_m double-depth offset"
    );

    // 2. Verify corner_smoothing = 0.0 vs 1.0 vs 1.9 produces strictly monotonic corner arc width.
    let make_bent_waypoints = |smoothing: f32| {
        vec![
            DepthWaypoint {
                depth_m: 0.0,
                bone: None,
                offset_local: [0.0, 0.0, 0.0],
                tangent_local: Some([0.0, 1.0, 0.0]),
                radius_m: Some(0.025),
                corner_smoothing: Some(smoothing),
                pre_resolved_corridor_local: true,
            },
            DepthWaypoint {
                depth_m: 0.06,
                bone: None,
                offset_local: [0.0, 0.06, 0.0],
                tangent_local: None,
                radius_m: Some(0.035),
                corner_smoothing: Some(smoothing),
                pre_resolved_corridor_local: true,
            },
            DepthWaypoint {
                depth_m: 0.24,
                bone: None,
                offset_local: [0.12, 0.24, -0.06],
                tangent_local: None,
                radius_m: Some(0.018),
                corner_smoothing: Some(smoothing),
                pre_resolved_corridor_local: true,
            },
        ]
    };

    let wp_s0 = make_bent_waypoints(0.0);
    let wp_s1 = make_bent_waypoints(1.0);
    let wp_s19 = make_bent_waypoints(1.9);

    let chord_mid = Vec3::new(0.0, 0.03, 0.0);
    let (p_s0, _) = sample_corridor_hermite_spline_at_depth(&wp_s0, [0.0, 0.0], 0.24, 0.03);
    let (p_s1, _) = sample_corridor_hermite_spline_at_depth(&wp_s1, [0.0, 0.0], 0.24, 0.03);
    let (p_s19, _) = sample_corridor_hermite_spline_at_depth(&wp_s19, [0.0, 0.0], 0.24, 0.03);

    let dev_0 = (p_s0 - chord_mid).length();
    let dev_1 = (p_s1 - chord_mid).length();
    let dev_19 = (p_s19 - chord_mid).length();
    assert!(
        dev_0 < 1e-5,
        "corner_smoothing=0.0 must follow exact sharp linear chord (dev={dev_0})"
    );
    assert!(
        dev_0 < dev_1 && dev_1 < dev_19,
        "corner arc deviation must increase strictly monotonically with smoothing: s0={dev_0:.6}, s1={dev_1:.6}, s1.9={dev_19:.6}"
    );
    assert!(
        ((dev_19 / dev_1) - 1.9).abs() < 0.05,
        "Hermite handle scaling should be nearly proportional to corner_smoothing: ratio={:.3}",
        dev_19 / dev_1
    );

    // 3. Uneven knot spacing (0.0, 0.06, 0.24): physical depth 0.06 hits knot 1 exactly,
    //    and 0.15 hits the midpoint of segment 1..2 (NOT the midpoint of 0..2).
    let (at_knot1, _) = sample_corridor_hermite_spline_at_depth(&wp_s0, [0.0, 0.0], 0.24, 0.06);
    let (at_seg2_mid, _) = sample_corridor_hermite_spline_at_depth(&wp_s0, [0.0, 0.0], 0.24, 0.15);
    assert!(
        (at_knot1 - Vec3::new(0.0, 0.06, 0.0)).length() < 1e-5,
        "uneven knot 1 must be hit at exact physical depth 0.06m, got {at_knot1:?}"
    );
    let expected_seg2_mid = Vec3::new(0.06, 0.15, -0.03);
    assert!(
        (at_seg2_mid - expected_seg2_mid).length() < 1e-5,
        "physical depth 0.15m must hit midpoint of [0.06, 0.24] segment ({expected_seg2_mid:?}), got {at_seg2_mid:?}"
    );

    // 4. Continuous piecewise-linear effective_corridor_radius interpolation (zero step jumps!).
    let radius_wps = vec![
        DepthWaypoint {
            depth_m: 0.0,
            bone: None,
            offset_local: [0.0, 0.0, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.020),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
        DepthWaypoint {
            depth_m: 0.08,
            bone: None,
            offset_local: [0.0, 0.08, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.040),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
        DepthWaypoint {
            depth_m: 0.20,
            bone: None,
            offset_local: [0.0, 0.20, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.016),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
    ];
    let corridor = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.20,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };
    let opts = CorridorExtendedOptions {
        waypoints: &radius_wps,
        parent_scale: 1.0,
        ..Default::default()
    };

    let probe_r = 0.020;
    let mut prev_strain: Option<f32> = None;
    let mut max_step_jump = 0.0_f32;
    let steps = 200;
    for i in 0..=steps {
        let d = (i as f32 / steps as f32) * 0.20;
        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, d - 0.18, 0.0), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, d, 0.0),
            probe_radius_m: probe_r,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let out = solve_corridor_contact_extended(&input, &opts, None);
        assert!(out.base.telemetry.entry_contact);
        let strain = out.base.telemetry.radial_strain;
        let expected_r = if d <= 0.08 {
            0.020 + (0.040 - 0.020) * (d / 0.08)
        } else {
            0.040 + (0.016 - 0.040) * ((d - 0.08) / 0.12)
        };
        let expected_strain = probe_r / expected_r;
        assert!(
            (strain - expected_strain).abs() < 1e-4,
            "at depth={d:.4}m expected piecewise-linear radial_strain={expected_strain:.5}, got {strain:.5}"
        );
        if let Some(prev) = prev_strain {
            max_step_jump = max_step_jump.max((strain - prev).abs());
        }
        prev_strain = Some(strain);
    }
    assert!(
        max_step_jump < 0.02,
        "continuous radius interpolation must have zero step-jump discontinuities (max delta={max_step_jump:.5})"
    );
}

// ============================================================================
// Test 2: 6-bone articulated flexible probe progressive S-curve conformance
// ============================================================================
#[test]
fn articulated_six_bone_chain_conforms_progressively_through_curved_tunnel() {
    let chain = ChainProbeGeometry {
        chain_bone_ids: (900..906).collect(),
        segment_radii_m: vec![0.024, 0.023, 0.022, 0.020, 0.018, 0.015],
        max_bend_per_joint_deg: 10.0,
        segment_lengths_m: vec![0.035; 6],
        bend_cone_range_deg: 18.0,
    };
    assert_eq!(chain.chain_bone_ids.len(), 6);

    // 3-waypoint S-curved tunnel: curves strongly left/down then reverses right/up.
    let s_curve_waypoints = vec![
        DepthWaypoint {
            depth_m: 0.0,
            bone: None,
            offset_local: [0.0, 0.0, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.030),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
        DepthWaypoint {
            depth_m: 0.10,
            bone: None,
            offset_local: [0.055, 0.10, -0.015],
            tangent_local: Some([0.65, 0.74, -0.17]),
            radius_m: Some(0.028),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
        DepthWaypoint {
            depth_m: 0.21,
            bone: None,
            offset_local: [0.010, 0.21, 0.030],
            tangent_local: Some([-0.60, 0.75, 0.28]),
            radius_m: Some(0.026),
            corner_smoothing: Some(1.0),
            pre_resolved_corridor_local: true,
        },
    ];

    let corridor = CorridorGeometry {
        entry_radius_m: 0.030,
        min_depth_m: 0.0,
        max_depth_m: 0.21,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 30.0,
    };
    let opts = CorridorExtendedOptions {
        waypoints: &s_curve_waypoints,
        parent_scale: 1.0,
        ..Default::default()
    };

    let oblique_rot = Quat::from_rotation_z(20.0_f32.to_radians());
    let probe_axis = oblique_rot * Vec3::Y;
    let total_len = 0.21_f32;
    let dt = 1.0 / 60.0;

    // Build deterministic 60 Hz sweep: -0.08m -> +0.21m (120 frames) -> -0.08m (120 frames).
    let half_frames = 120usize;
    let total_frames = half_frames * 2;
    let mut prev_rots: Option<[Quat; 6]> = None;
    let mut prev_depth: Option<f32> = None;
    let mut max_frame_delta_deg = 0.0_f32;

    let mut checked_outside = false;
    let mut checked_shallow = false;
    let mut checked_full = false;
    let mut final_rots = [Quat::IDENTITY; 6];
    let mut final_weights = [0.0_f32; 6];

    for frame in 0..=total_frames {
        let u = if frame <= half_frames {
            frame as f32 / half_frames as f32
        } else {
            (total_frames - frame) as f32 / half_frames as f32
        };
        let depth = -0.08 + u * (0.21 - (-0.08));
        let tip_world = Vec3::new(0.0, depth, 0.0);
        let base_world = tip_world - probe_axis * total_len;

        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(base_world, oblique_rot),
            probe_tip_world: tip_world,
            probe_radius_m: 0.018,
            chain: Some(chain.clone()),
            prev_depth_m: prev_depth,
            dt,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let out = solve_corridor_contact_extended(&input, &opts, None);
        let ovs = &out.base.chain_bone_overrides;
        assert_eq!(ovs.len(), 6);

        let mut curr_rots = [Quat::IDENTITY; 6];
        let mut curr_weights = [0.0_f32; 6];
        for (idx, ov) in ovs.iter().enumerate() {
            assert_eq!(ov.bone_id, 900 + idx as u16);
            let q = Quat::from_array(ov.local_rotation.expect("chain rotation")).normalize();
            let angle_deg = q.angle_between(Quat::IDENTITY).to_degrees();
            let cap_deg = 10.0 + (idx as f32 / 5.0) * 18.0;
            assert!(
                angle_deg <= cap_deg + 1e-2,
                "frame {frame} joint {idx} (depth={depth:.3}m) exceeded progressive cap {cap_deg:.2} deg: got {angle_deg:.2} deg"
            );
            curr_rots[idx] = q;
            curr_weights[idx] = ov.weight;
        }

        if let Some(prev) = prev_rots {
            for idx in 0..6 {
                let delta_deg = prev[idx].angle_between(curr_rots[idx]).to_degrees();
                max_frame_delta_deg = max_frame_delta_deg.max(delta_deg);
            }
        }
        prev_rots = Some(curr_rots);
        prev_depth = Some(depth);

        // Outside capture (-0.08m): all 6 joints unengaged (weight == 0, identity rotation).
        if frame == 0 {
            checked_outside = true;
            for idx in 0..6 {
                assert!(
                    curr_weights[idx] == 0.0,
                    "outside capture joint {idx} must have weight 0.0, got {}",
                    curr_weights[idx]
                );
                assert!(
                    curr_rots[idx].angle_between(Quat::IDENTITY).to_degrees() < 1e-4,
                    "outside capture joint {idx} must be identity"
                );
            }
        }

        // Shallow entry (~+0.04m on inward pass): distal tip bends while proximal base stays straight!
        if frame <= half_frames && (depth - 0.04).abs() < 0.002 && !checked_shallow {
            checked_shallow = true;
            assert!(
                curr_weights[0] == 0.0 && curr_weights[1] == 0.0 && curr_weights[2] == 0.0,
                "at shallow depth={depth:.3}m proximal base joints 0..3 must be unengaged: {curr_weights:?}"
            );
            for (idx, rot) in curr_rots.iter().enumerate().take(3) {
                assert!(
                    rot.angle_between(Quat::IDENTITY).to_degrees() < 1e-4,
                    "at shallow depth={depth:.3}m proximal joint {idx} must stay straight"
                );
            }
            let tip_bend = curr_rots[5].angle_between(Quat::IDENTITY).to_degrees();
            let subtip_bend = curr_rots[4].angle_between(Quat::IDENTITY).to_degrees();
            assert!(
                curr_weights[5] > 0.99 && (tip_bend > 5.0 || subtip_bend > 5.0),
                "at shallow depth={depth:.3}m distal tip must actively bend into entry curve (w={:?}, subtip={subtip_bend:.2}, tip={tip_bend:.2})",
                &curr_weights[4..6]
            );
        }

        // Full depth (+0.21m): all 6 joints engaged, conforming along the S-curve, honoring progressive caps.
        if frame == half_frames {
            checked_full = true;
            for (idx, &w) in curr_weights.iter().enumerate() {
                assert!(
                    (w - 1.0).abs() < 1e-5,
                    "at full depth joint {idx} must be fully engaged, got weight={w}"
                );
            }
            let angles: Vec<f32> = curr_rots
                .iter()
                .map(|q| q.angle_between(Quat::IDENTITY).to_degrees())
                .collect();
            // Base strictly capped <= 10 deg; at least one distal joint bends beyond 10 deg using the progressive ramp.
            assert!(
                angles[0] <= 10.01,
                "base joint 0 must stay <= 10 deg cap, got {:.2}",
                angles[0]
            );
            let max_distal = angles[2..6].iter().copied().fold(0.0_f32, f32::max);
            assert!(
                max_distal > 10.5 && max_distal <= 28.01,
                "distal joints must exploit progressive bend ramp (10..28 deg) along S-curve: {angles:?}"
            );
            // Verify S-curve direction reversal along the articulated chain (opposite yaw signs).
            let z_components: Vec<f32> = curr_rots
                .iter()
                .map(|q| {
                    let (axis, ang) = q.to_axis_angle();
                    axis.z * ang
                })
                .collect();
            let has_pos_yaw = z_components.iter().any(|&v| v > 0.05);
            let has_neg_yaw = z_components.iter().any(|&v| v < -0.05);
            assert!(
                has_pos_yaw && has_neg_yaw,
                "S-curve tunnel must produce opposite bend signs across proximal/distal joints: {z_components:?}"
            );
        }

        if frame == total_frames {
            final_rots = curr_rots;
            final_weights = curr_weights;
        }
    }

    assert!(checked_outside && checked_shallow && checked_full);
    assert!(
        max_frame_delta_deg < 6.5,
        "60 Hz insertion/withdrawal sweep must remain smooth without joint popping (max_frame_delta={max_frame_delta_deg:.2} deg)"
    );
    for idx in 0..6 {
        assert_eq!(
            final_weights[idx], 0.0,
            "withdrawal to -0.08m must return joint {idx} weight to 0.0"
        );
        assert!(
            final_rots[idx].angle_between(Quat::IDENTITY).to_degrees() < 1e-4,
            "withdrawal to -0.08m must return joint {idx} cleanly to identity"
        );
    }
}

// ============================================================================
// Test 3: Multi-corridor aim-weighted arbitration, rear-hemisphere rejection & anti-chatter
// ============================================================================
#[test]
fn multi_corridor_aim_weighted_arbitration_rejects_rear_hemisphere_and_prevents_chatter() {
    let pos_a = Vec3::new(0.0, 0.0, 1.0);
    // Corridor facing -Y means outward opening normal is -Y and inward tunnel axis is +Y (`Quat::IDENTITY`).
    let rot_a = Quat::IDENTITY;
    let inward_a = (rot_a * Vec3::Y).normalize();

    let pos_b = Vec3::new(0.07, 0.01, 0.94);
    let rot_b = (Quat::from_rotation_z(-18.0_f32.to_radians())
        * Quat::from_rotation_x(-10.0_f32.to_radians()))
    .normalize();
    let inward_b = (rot_b * Vec3::Y).normalize();

    let geom = CorridorGeometry {
        entry_radius_m: 0.04,
        min_depth_m: 0.0,
        max_depth_m: 0.20,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };

    let candidates = [
        CorridorCandidate {
            id: "corridor_a",
            corridor_world: TransformPod::from_glam(pos_a, rot_a),
            corridor: geom.clone(),
            approach_angle_deg: 100.0,
            aim_angle_deg: 22.0,
            hold_aim_angle_deg: 38.0,
        },
        CorridorCandidate {
            id: "corridor_b",
            corridor_world: TransformPod::from_glam(pos_b, rot_b),
            corridor: geom,
            approach_angle_deg: 100.0,
            aim_angle_deg: 22.0,
            hold_aim_angle_deg: 38.0,
        },
    ];
    let cfg = CorridorSelectionConfig::default();

    // 1. Rear-hemisphere probe behind corridor_a (+Y, approaching from behind head/torso) MUST be rejected!
    for (axis_opt, tip_offset) in [
        (Some(Vec3::Y), Vec3::new(0.0, 0.02, 0.0)),
        (Some(Vec3::NEG_Y), Vec3::new(0.0, 0.01, 0.0)),
        (None, Vec3::new(0.0, 0.015, 0.0)),
    ] {
        let rear_base = TransformPod::from_glam(pos_a + Vec3::new(0.0, 0.16, 0.0), Quat::IDENTITY);
        let rear_tip = pos_a + tip_offset;
        let res = select_best_corridor(rear_base, rear_tip, axis_opt, &candidates, None, &cfg);
        assert_eq!(
            res.selected_id, None,
            "rear-hemisphere approach behind corridor_a must be rejected even near origin (axis={axis_opt:?})"
        );
    }

    // 2. Probe equidistant between corridor_a and corridor_b selects corridor_b when aimed cleanly at corridor_b.
    let midpoint = 0.5 * (pos_a + pos_b);
    let base_aim_b = TransformPod::from_glam(midpoint - inward_b * 0.16, rot_b);
    let res_aim_b =
        select_best_corridor(base_aim_b, midpoint, Some(inward_b), &candidates, None, &cfg);
    assert_eq!(
        res_aim_b.selected_id.as_deref(),
        Some("corridor_b"),
        "equidistant probe aimed along corridor_b must win via aim_weight"
    );
    assert!(res_aim_b.aim_angle_deg < 0.5);

    let base_aim_a = TransformPod::from_glam(midpoint - inward_a * 0.16, rot_a);
    let res_aim_a =
        select_best_corridor(base_aim_a, midpoint, Some(inward_a), &candidates, None, &cfg);
    assert_eq!(
        res_aim_a.selected_id.as_deref(),
        Some("corridor_a"),
        "equidistant probe aimed along corridor_a must win via aim_weight"
    );

    // 3. Smooth sweep from corridor_a to corridor_b while locked onto corridor_a:
    //    proves hysteresis (hold_aim_angle_deg + lock_bonus) delays handoff past midpoint and allows at most 1 clean switch.
    let mut locked: Option<String> = Some("corridor_a".to_string());
    let mut switches = 0usize;
    let mut switch_t: Option<f32> = None;
    let sweep_steps = 80usize;

    for step in 0..=sweep_steps {
        let t = step as f32 / sweep_steps as f32;
        let tip = pos_a.lerp(pos_b, t);
        let rot = rot_a.slerp(rot_b, t).normalize();
        let axis = (rot * Vec3::Y).normalize();
        let base = TransformPod::from_glam(tip - axis * 0.16, rot);

        let res = select_best_corridor(base, tip, Some(axis), &candidates, locked.as_deref(), &cfg);
        assert!(
            res.selected_id.is_some(),
            "sweep step {step} (t={t:.2}) must stay engaged with one corridor"
        );
        if res.selected_id != locked {
            switches += 1;
            if switch_t.is_none() {
                switch_t = Some(t);
            }
            locked = res.selected_id;
        }
    }

    assert_eq!(
        switches, 1,
        "sweep across midpoint must produce exactly 1 clean switch (zero chatter), got {switches}"
    );
    assert_eq!(locked.as_deref(), Some("corridor_b"));
    assert!(
        switch_t.unwrap_or(0.0) > 0.52,
        "lock_bonus + hold_aim_angle_deg must hold corridor_a past the geometric midpoint (switch_t={switch_t:?})"
    );

    // 4. Rapid oscillatory jitter around the midpoint while locked on corridor_a produces ZERO chatter.
    let mut jitter_locked: Option<String> = Some("corridor_a".to_string());
    let mut jitter_switches = 0usize;
    for k in 0..40 {
        let osc = ((k as f32) * 0.9).sin();
        let t = 0.50 + 0.08 * osc;
        let tip = pos_a.lerp(pos_b, t);
        let rot = rot_a.slerp(rot_b, t).normalize();
        let axis = (rot * Vec3::Y).normalize();
        let base = TransformPod::from_glam(tip - axis * 0.16, rot);
        let res = select_best_corridor(
            base,
            tip,
            Some(axis),
            &candidates,
            jitter_locked.as_deref(),
            &cfg,
        );
        if res.selected_id != jitter_locked {
            jitter_switches += 1;
            jitter_locked = res.selected_id;
        }
    }
    assert_eq!(
        jitter_switches, 0,
        "micro-oscillation across midpoint must not cause chatter while locked (switches={jitter_switches})"
    );
}

// ============================================================================
// Test 4: Dynamic prop dimensions & taper radii scale soft-tissue openings monotonically
// ============================================================================
#[test]
fn dynamic_prop_dimensions_and_taper_radii_scale_soft_tissue_openings_monotonically() {
    let pack = parse_manifest_toml(
        r#"
schema_version = 1

[pack]
id = "backlot.test.prop-scaling"
name = "Dynamic Prop Taper Scaling"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.tonic_vial_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.011
segment_radii_m = [0.022, 0.016, 0.011]
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.065
compliance = 0.0

[[contact_drivers]]
id = "soft_tissue_opening"
target_role = "target"
source_socket = "mouth_entry"
inputs = ["anticipated_radial_strain", "radial_strain"]

  [[contact_drivers.targets]]
  bone = "@role:face.jaw"
  channel = "rot_x_deg"
  source = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [0.5, 16.0], [1.0, 32.0], [1.8, 52.0]]
  clamp = [0.0, 54.0]
  spring_freq_hz = 10.0
  damping = 0.85

  [[contact_drivers.targets]]
  bone = "@role:face.lip_lower"
  channel = "pos_z_mm"
  source = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [0.5, -4.5], [1.0, -9.0], [1.8, -16.0]]
  clamp = [-18.0, 0.0]
  spring_freq_hz = 10.0
  damping = 0.85

  [[contact_drivers.targets]]
  bone = "@role:face.lip_upper"
  channel = "pos_z_mm"
  source = "anticipated_radial_strain"
  curve = [[0.0, 0.0], [0.5, 3.0], [1.0, 6.0], [1.8, 11.0]]
  clamp = [0.0, 12.0]
  spring_freq_hz = 10.0
  damping = 0.85

  [[contact_drivers.targets]]
  bone = "@role:face.cheek_l"
  channel = "pos_x_mm"
  source = "radial_strain"
  curve = [[0.0, 0.0], [0.5, 4.0], [1.0, 9.0], [1.8, 16.5]]
  clamp = [0.0, 18.0]
  spring_freq_hz = 9.0
  damping = 0.80

  [[contact_drivers.targets]]
  bone = "@role:face.cheek_r"
  channel = "pos_x_mm"
  source = "radial_strain"
  curve = [[0.0, 0.0], [0.5, -4.0], [1.0, -9.0], [1.8, -16.5]]
  clamp = [-18.0, 0.0]
  spring_freq_hz = 9.0
  damping = 0.80

[[scenes]]
id = "prop_opening_probe"
display_name = "Prop Opening Probe"
entry_node = "feed"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "feed"
duration_sec = 4.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "tonic_vial_tip"
  target_bone = "mouth_entry"
  min_depth_m = 0.0
  max_depth_m = 0.065
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@prop"
  anim_clip = "feed_loop"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
    )
    .expect("parse prop-scaling manifest");

    let jaw_id = resolve_bone_id("@role:face.jaw");
    let lip_lo_id = resolve_bone_id("@role:face.lip_lower");
    let lip_hi_id = resolve_bone_id("@role:face.lip_upper");
    let cheek_l_id = resolve_bone_id("@role:face.cheek_l");
    let cheek_r_id = resolve_bone_id("@role:face.cheek_r");
    let driver_clip_hash = hash_canonical_str("__backlot_reactive_drivers:clip");

    #[derive(Debug, Clone, Copy)]
    struct OpeningMetrics {
        pre_contact_jaw_deg: f32,
        pre_contact_lip_part_mm: f32,
        peak_jaw_deg: f32,
        peak_lip_part_mm: f32,
        peak_cheek_l_mm: f32,
        peak_cheek_r_abs_mm: f32,
    }

    let run_for_prop_radius = |prop_name: &str, radius_m: f32| -> OpeningMetrics {
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();

        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, -0.60, 0.0), Quat::IDENTITY),
            skel,
            false,
        );
        let h_targ = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);

        let targ_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        let head_pos = bone_tf(&targ_bones, SKEL_HEAD).position_vec3();

        let set_hand_depth = |bridge: &mut MockBridge, depth_m: f32| {
            let mut init_bones = default_biped_bones(
                TransformPod::from_glam(Vec3::new(0.0, -0.60, 0.0), Quat::IDENTITY),
                skel,
            );
            for (id, tf) in &mut init_bones {
                if *id == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(
                        head_pos + Vec3::new(0.0, depth_m, 0.0),
                        Quat::IDENTITY,
                    );
                }
            }
            bridge.set_actor_bones(h_init, init_bones);
        };

        bridge.set_actor_bones(h_targ, targ_bones);
        set_hand_depth(&mut bridge, -0.04);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("backlot.test.prop-scaling:prop_opening_probe"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start prop_opening_probe");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
        let mut cmds = Vec::new();
        let mut tick = 1u64;

        let extract = |cmds: &[SceneCommand]| -> Option<(f32, f32, f32, f32, f32)> {
            let ovs = cmds.iter().find_map(|c| match c {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    ..
                } if *actor == h_targ && *clip_hash == driver_clip_hash => Some(overrides),
                _ => None,
            })?;
            let jaw = ovs
                .iter()
                .find(|o| o.bone_id == jaw_id)
                .and_then(|o| o.local_rotation)
                .map(quat_angle_deg)
                .unwrap_or(0.0);
            let lip_lo_z = ovs
                .iter()
                .find(|o| o.bone_id == lip_lo_id)
                .and_then(|o| o.local_translation)
                .map(|t| t[2] * 1000.0)
                .unwrap_or(0.0);
            let lip_hi_z = ovs
                .iter()
                .find(|o| o.bone_id == lip_hi_id)
                .and_then(|o| o.local_translation)
                .map(|t| t[2] * 1000.0)
                .unwrap_or(0.0);
            let cheek_l_x = ovs
                .iter()
                .find(|o| o.bone_id == cheek_l_id)
                .and_then(|o| o.local_translation)
                .map(|t| t[0] * 1000.0)
                .unwrap_or(0.0);
            let cheek_r_x = ovs
                .iter()
                .find(|o| o.bone_id == cheek_r_id)
                .and_then(|o| o.local_translation)
                .map(|t| t[0] * 1000.0)
                .unwrap_or(0.0);
            Some((jaw, lip_lo_z, lip_hi_z, cheek_l_x, cheek_r_x))
        };

        // Phase A: Pre-contact approach at depth = -0.04m (BEFORE lip touch!).
        let mut pre_jaw = 0.0_f32;
        let mut pre_lip_part = 0.0_f32;
        for _ in 0..25 {
            set_hand_depth(&mut bridge, -0.04);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            world.attached_props.clear();
            world.attached_props.push(AttachedPropSnapshot::from_half_extents(
                h_init,
                hash_canonical_str(prop_name),
                SKEL_R_HAND,
                [radius_m, radius_m, 0.09],
            ));
            cmds.clear();
            runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
            if matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)) {
                let tel = runner
                    .corridor_telemetry(sid, "mouth_entry")
                    .expect("approach telemetry");
                assert!(
                    !tel.entry_contact,
                    "depth=-0.04m must NOT be in entry_contact yet"
                );
                assert!(
                    tel.anticipated_radial_strain > 0.05,
                    "{prop_name}: pre-contact approach must produce positive anticipated_radial_strain, got {}",
                    tel.anticipated_radial_strain
                );
                if let Some((jaw, lip_lo, lip_hi, _, _)) = extract(&cmds) {
                    pre_jaw = pre_jaw.max(jaw);
                    pre_lip_part = pre_lip_part.max(lip_hi - lip_lo);
                }
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
            tick += 1;
        }

        // Phase B: Engaged insertion to depth = +0.055m (tapered wide body enters mouth).
        let mut peak_jaw = 0.0_f32;
        let mut peak_lip_part = 0.0_f32;
        let mut peak_cheek_l = 0.0_f32;
        let mut peak_cheek_r_abs = 0.0_f32;
        for step in 0..35 {
            let depth = if step < 10 {
                -0.04 + (step as f32 / 9.0) * 0.095
            } else {
                0.055
            };
            set_hand_depth(&mut bridge, depth);
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            world.attached_props.clear();
            world.attached_props.push(AttachedPropSnapshot::from_half_extents(
                h_init,
                hash_canonical_str(prop_name),
                SKEL_R_HAND,
                [radius_m, radius_m, 0.09],
            ));
            cmds.clear();
            runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
            if let Some((jaw, lip_lo, lip_hi, cheek_l, cheek_r)) = extract(&cmds) {
                peak_jaw = peak_jaw.max(jaw);
                peak_lip_part = peak_lip_part.max(lip_hi - lip_lo);
                peak_cheek_l = peak_cheek_l.max(cheek_l);
                peak_cheek_r_abs = peak_cheek_r_abs.max((-cheek_r).max(0.0));
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
            tick += 1;
        }

        OpeningMetrics {
            pre_contact_jaw_deg: pre_jaw,
            pre_contact_lip_part_mm: pre_lip_part,
            peak_jaw_deg: peak_jaw,
            peak_lip_part_mm: peak_lip_part,
            peak_cheek_l_mm: peak_cheek_l,
            peak_cheek_r_abs_mm: peak_cheek_r_abs,
        }
    };

    let narrow = run_for_prop_radius("narrow_vial", 0.009);
    let standard = run_for_prop_radius("frontier_medicine_bottle", 0.022);
    let wide = run_for_prop_radius("wide_canteen", 0.036);

    // Pre-contact anticipation must open jaw & part lips BEFORE lip touch for all 3 props!
    for (name, m) in [("narrow", narrow), ("standard", standard), ("wide", wide)] {
        assert!(
            m.pre_contact_jaw_deg > 2.5,
            "{name}: pre-contact jaw must open smoothly before lip touch, got {:.2} deg",
            m.pre_contact_jaw_deg
        );
        assert!(
            m.pre_contact_lip_part_mm > 1.0,
            "{name}: pre-contact lips must part smoothly before lip touch, got {:.2} mm",
            m.pre_contact_lip_part_mm
        );
    }

    // Strict monotonicity across all soft-tissue openings: narrow < standard < wide!
    assert!(
        narrow.pre_contact_jaw_deg < standard.pre_contact_jaw_deg
            && standard.pre_contact_jaw_deg < wide.pre_contact_jaw_deg,
        "pre-contact jaw must scale monotonically: narrow={narrow:?}, standard={standard:?}, wide={wide:?}"
    );
    assert!(
        narrow.peak_jaw_deg < standard.peak_jaw_deg && standard.peak_jaw_deg < wide.peak_jaw_deg,
        "peak jaw opening must satisfy narrow < standard < wide: {:.2} < {:.2} < {:.2}",
        narrow.peak_jaw_deg,
        standard.peak_jaw_deg,
        wide.peak_jaw_deg
    );
    assert!(
        narrow.peak_lip_part_mm < standard.peak_lip_part_mm
            && standard.peak_lip_part_mm < wide.peak_lip_part_mm,
        "peak lip parting must satisfy narrow < standard < wide: {:.2} < {:.2} < {:.2}",
        narrow.peak_lip_part_mm,
        standard.peak_lip_part_mm,
        wide.peak_lip_part_mm
    );
    assert!(
        narrow.peak_cheek_l_mm < standard.peak_cheek_l_mm
            && standard.peak_cheek_l_mm < wide.peak_cheek_l_mm,
        "peak left cheek expansion must satisfy narrow < standard < wide: {:.2} < {:.2} < {:.2}",
        narrow.peak_cheek_l_mm,
        standard.peak_cheek_l_mm,
        wide.peak_cheek_l_mm
    );
    assert!(
        narrow.peak_cheek_r_abs_mm < standard.peak_cheek_r_abs_mm
            && standard.peak_cheek_r_abs_mm < wide.peak_cheek_r_abs_mm,
        "peak right cheek expansion must satisfy narrow < standard < wide: {:.2} < {:.2} < {:.2}",
        narrow.peak_cheek_r_abs_mm,
        standard.peak_cheek_r_abs_mm,
        wide.peak_cheek_r_abs_mm
    );
}

// ============================================================================
// Test 5: Orifice grip drag, reversal follow-through, and framerate invariance
// ============================================================================
#[test]
fn orifice_grip_drag_and_reversal_follow_through_are_framerate_invariant() {
    let corridor = CorridorGeometry {
        entry_radius_m: 0.032,
        min_depth_m: 0.0,
        max_depth_m: 0.20,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };
    let hand_grip = HandGripConformingConfig {
        stroke_drag: 0.70,
        stroke_follow_through: 0.65,
        max_offset_m: 0.035,
    };
    let opts = CorridorExtendedOptions {
        hand_grip: Some(hand_grip),
        parent_scale: 1.0,
        ..Default::default()
    };

    let drivers = vec![ContactDriverSpec {
        id: "orifice_grip_tissue".to_string(),
        target_role: Some("target".to_string()),
        source_socket: Some("entry_orifice".to_string()),
        source_part: None,
        inputs: vec![
            "stroke_drag_mm".to_string(),
            "follow_through_mm".to_string(),
            "grip_offset_mm".to_string(),
            "rub_intensity".to_string(),
        ],
        targets: vec![
            ContactDriverTargetSpec {
                bone: "@role:face.lip_lower".to_string(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("stroke_drag_mm".to_string()),
                curve: vec![[-15.0, -10.0], [0.0, 0.0], [15.0, 10.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-12.0, 12.0]),
                spring_freq_hz: None,
                damping: None,
            },
            ContactDriverTargetSpec {
                bone: "@role:face.lip_upper".to_string(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("follow_through_mm".to_string()),
                curve: vec![[-15.0, -10.0], [0.0, 0.0], [15.0, 10.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-12.0, 12.0]),
                spring_freq_hz: None,
                damping: None,
            },
            ContactDriverTargetSpec {
                bone: "@role:face.lip_corner_l".to_string(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("grip_offset_mm".to_string()),
                curve: vec![[-20.0, -12.0], [0.0, 0.0], [20.0, 12.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-15.0, 15.0]),
                spring_freq_hz: None,
                damping: None,
            },
            ContactDriverTargetSpec {
                bone: "@role:aux.chest_l".to_string(),
                channel: ContactDriverChannel::ScaleUniform,
                source: Some("rub_intensity".to_string()),
                curve: vec![[0.0, 0.0], [1.0, 0.12]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 0.15]),
                spring_freq_hz: None,
                damping: None,
            },
        ],
    }];

    #[derive(Debug, Clone, Copy)]
    struct SimSummary {
        peak_inward_drag_m: f32,
        peak_outward_drag_m: f32,
        peak_follow_through_m: f32,
        peak_rub_intensity: f32,
        driver_peak_drag_mm: f32,
        driver_peak_ft_mm: f32,
        driver_peak_grip_mm: f32,
        driver_peak_rub_scale: f32,
    }

    let lip_lo_id = resolve_bone_id("@role:face.lip_lower");
    let lip_hi_id = resolve_bone_id("@role:face.lip_upper");
    let corner_l_id = resolve_bone_id("@role:face.lip_corner_l");
    let cheek_l_id = resolve_bone_id("@role:aux.chest_l");

    let simulate_hz = |hz: usize| -> SimSummary {
        let dt = 1.0 / hz as f32;
        let total_steps = hz * 2; // 2.0 full seconds
        let mut hyst = CorridorHysteresisState::default();
        let mut driver_rt = ContactDriverRuntime::new();
        let mut prev_depth: Option<f32> = None;

        let mut peak_inward_drag = 0.0_f32;
        let mut peak_outward_drag = 0.0_f32;
        let mut peak_ft = 0.0_f32;
        let mut peak_rub = 0.0_f32;
        let mut drv_drag = 0.0_f32;
        let mut drv_ft = 0.0_f32;
        let mut drv_grip = 0.0_f32;
        let mut drv_rub = 0.0_f32;

        for step in 0..=total_steps {
            let t = step as f32 * dt;
            let depth = 0.08 + 0.06 * (TAU * 1.25 * t).sin();
            let input = CorridorSolveInput {
                corridor_world: TransformPod::IDENTITY,
                corridor: corridor.clone(),
                probe_base_world: TransformPod::from_glam(
                    Vec3::new(0.0, depth - 0.18, 0.0),
                    Quat::IDENTITY,
                ),
                probe_tip_world: Vec3::new(0.0, depth, 0.0),
                probe_radius_m: 0.026,
                chain: None,
                prev_depth_m: prev_depth,
                dt,
                probe_yield: 1.0,
                corridor_yield: 0.0,
            };
            let out = solve_corridor_contact_extended(&input, &opts, Some(&mut hyst));
            let tel = &out.base.telemetry;
            prev_depth = Some(depth);

            if step > 0 {
                // Verify drag sign strictly matches axial stroke direction.
                if tel.axial_velocity_mps > 0.05 {
                    assert!(
                        tel.stroke_drag_m > 0.0,
                        "hz={hz} t={t:.3}: inward stroke must produce positive stroke_drag_m"
                    );
                } else if tel.axial_velocity_mps < -0.05 {
                    assert!(
                        tel.stroke_drag_m < 0.0,
                        "hz={hz} t={t:.3}: withdrawal stroke must produce negative stroke_drag_m"
                    );
                }
            }

            let mut corridors_map = BTreeMap::new();
            corridors_map.insert("entry_orifice".to_string(), tel.clone());
            let eval = driver_rt.evaluate_for_role(
                Some("target"),
                &drivers,
                &corridors_map,
                &BTreeMap::new(),
                dt,
            );

            // Evaluate steady-state window `t >= 0.4s` (avoiding t=0 startup impulse).
            if t >= 0.4 {
                peak_inward_drag = peak_inward_drag.max(tel.stroke_drag_m);
                peak_outward_drag = peak_outward_drag.min(tel.stroke_drag_m);
                peak_ft = peak_ft.max(tel.follow_through_m.abs());
                peak_rub = peak_rub.max(tel.rub_intensity);

                for ov in &eval.bone_overrides {
                    if ov.bone_id == lip_lo_id {
                        if let Some(tr) = ov.local_translation {
                            drv_drag = drv_drag.max((tr[1] * 1000.0).abs());
                        }
                    } else if ov.bone_id == lip_hi_id {
                        if let Some(tr) = ov.local_translation {
                            drv_ft = drv_ft.max((tr[1] * 1000.0).abs());
                        }
                    } else if ov.bone_id == corner_l_id {
                        if let Some(tr) = ov.local_translation {
                            drv_grip = drv_grip.max((tr[1] * 1000.0).abs());
                        }
                    } else if ov.bone_id == cheek_l_id {
                        if let Some(sc) = ov.local_scale {
                            drv_rub = drv_rub.max(sc[0] - 1.0);
                        }
                    }
                }
            }
        }

        SimSummary {
            peak_inward_drag_m: peak_inward_drag,
            peak_outward_drag_m: peak_outward_drag,
            peak_follow_through_m: peak_ft,
            peak_rub_intensity: peak_rub,
            driver_peak_drag_mm: drv_drag,
            driver_peak_ft_mm: drv_ft,
            driver_peak_grip_mm: drv_grip,
            driver_peak_rub_scale: drv_rub,
        }
    };

    let s30 = simulate_hz(30);
    let s60 = simulate_hz(60);
    let s120 = simulate_hz(120);

    for (hz, s) in [(30, s30), (60, s60), (120, s120)] {
        assert!(
            s.peak_inward_drag_m > 0.005,
            "{hz}Hz: expected positive inward stroke drag, got {s:?}"
        );
        assert!(
            s.peak_outward_drag_m < -0.005,
            "{hz}Hz: expected negative outward stroke drag, got {s:?}"
        );
        assert!(
            s.peak_follow_through_m > 0.0005,
            "{hz}Hz: expected inertial reversal follow-through kick, got {s:?}"
        );
        assert!(
            s.peak_rub_intensity > 0.45,
            "{hz}Hz: expected strong rub_intensity during brisk strokes, got {s:?}"
        );
        assert!(
            s.driver_peak_drag_mm > 3.0
                && s.driver_peak_ft_mm > 0.3
                && s.driver_peak_grip_mm > 3.0
                && s.driver_peak_rub_scale > 0.05,
            "{hz}Hz: ContactDriverRuntime must drive all 4 grip/rub channels: {s:?}"
        );
    }

    // Framerate invariance across 30 / 60 / 120 Hz:
    // 1) Peak inward & outward drag agree within 2.5% across 30 / 60 / 120 Hz.
    let drag_in_spread = (s120.peak_inward_drag_m - s30.peak_inward_drag_m).abs()
        / s60.peak_inward_drag_m.max(1e-6);
    let drag_out_spread = (s120.peak_outward_drag_m - s30.peak_outward_drag_m).abs()
        / s60.peak_outward_drag_m.abs().max(1e-6);
    assert!(
        drag_in_spread < 0.025 && drag_out_spread < 0.025,
        "peak stroke_drag must be framerate invariant across 30/60/120Hz (in_spread={drag_in_spread:.4}, out_spread={drag_out_spread:.4}): s30={s30:?}, s60={s60:?}, s120={s120:?}"
    );

    // 2) Reversal follow-through overshoot agrees within tight tolerance (< 1.5 mm absolute and < 22% 60 vs 120Hz).
    let ft_diff_60_120_m = (s120.peak_follow_through_m - s60.peak_follow_through_m).abs();
    let ft_diff_30_120_m = (s120.peak_follow_through_m - s30.peak_follow_through_m).abs();
    assert!(
        ft_diff_30_120_m < 0.0015 && (ft_diff_60_120_m / s120.peak_follow_through_m.max(1e-6)) < 0.22,
        "reversal follow-through overshoot must agree tightly across 30/60/120Hz: s30={:.5}m, s60={:.5}m, s120={:.5}m",
        s30.peak_follow_through_m,
        s60.peak_follow_through_m,
        s120.peak_follow_through_m
    );
}

// ============================================================================
// Test 6: Peak-depth impact detector, 0.15s cooldown gating & hysteretic sliding foley
// ============================================================================
#[test]
fn peak_depth_impact_detector_cooldown_gating_and_hysteretic_sliding_foley() {
    let corridor = CorridorGeometry {
        entry_radius_m: 0.035,
        min_depth_m: 0.0,
        max_depth_m: 0.20,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };
    let opts = CorridorExtendedOptions {
        parent_scale: 1.0,
        ..Default::default()
    };
    let dt = 1.0 / 60.0;

    let step_corridor = |depth: f32,
                         prev_depth: &mut Option<f32>,
                         hyst: &mut CorridorHysteresisState| {
        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(
                Vec3::new(0.0, depth - 0.18, 0.0),
                Quat::IDENTITY,
            ),
            probe_tip_world: Vec3::new(0.0, depth, 0.0),
            probe_radius_m: 0.025,
            chain: None,
            prev_depth_m: *prev_depth,
            dt,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let out = solve_corridor_contact_extended(&input, &opts, Some(hyst));
        *prev_depth = Some(depth);
        out.base.telemetry
    };

    // Regime 1: Slow gentle drift (0.03 m/s peak velocity) -> ZERO impact & NEVER sliding.
    {
        let mut hyst = CorridorHysteresisState::default();
        let mut prev = None;
        let amp = 0.015_f32;
        let omega = 0.03 / amp; // peak velocity = amp * omega = 0.03 m/s
        for i in 0..180 {
            let t = i as f32 * dt;
            let depth = 0.06 + amp * (omega * t).sin();
            let tel = step_corridor(depth, &mut prev, &mut hyst);
            assert_eq!(
                tel.impact_impulse, 0.0,
                "slow gentle drift must never fire impact_impulse (frame {i})"
            );
            assert!(
                !tel.is_sliding,
                "slow gentle drift (0.03 m/s) must never trigger is_sliding (frame {i})"
            );
        }
    }

    // Regime 2: Fast rhythmic cycles (4 strokes over 2.4s, ~0.9 m/s inward peak, >= 0.08m depth).
    {
        let mut hyst = CorridorHysteresisState::default();
        let mut prev = None;
        let freq_hz = 4.0 / 2.4; // 4 full cycles in 2.4s
        let mut impact_times: Vec<f32> = Vec::new();
        let mut peak_vel_seen = 0.0_f32;

        for i in 0..=144 {
            let t = i as f32 * dt;
            // Ranges [0.010, 0.180] m, peak inward velocity = 0.085 * TAU * (4/2.4) ~= 0.89 m/s.
            let depth = 0.095 - 0.085 * (TAU * freq_hz * t).cos();
            let tel = step_corridor(depth, &mut prev, &mut hyst);
            peak_vel_seen = peak_vel_seen.max(tel.axial_velocity_mps);
            if tel.impact_impulse > 0.0 {
                assert!(
                    tel.depth_m >= 0.08,
                    "impact must fire near peak depth (>= 0.08m), got {:.4}m at t={t:.3}s",
                    tel.depth_m
                );
                impact_times.push(t);
            }
        }

        assert!(
            peak_vel_seen > 0.85,
            "rhythmic stroke should reach ~0.9 m/s inward, got {peak_vel_seen:.3}"
        );
        assert_eq!(
            impact_times.len(),
            4,
            "4 rhythmic strokes must fire exactly 4 distinct peak-depth impacts, got {impact_times:?}"
        );
        for w in impact_times.windows(2) {
            assert!(
                w[1] - w[0] >= 0.149,
                "consecutive impacts must respect 0.15s cooldown: {impact_times:?}"
            );
        }

        // Explicit 0.15s cooldown gate stress test: two rapid inward reversals 0.08s apart.
        let mut hyst_cd = CorridorHysteresisState::default();
        let mut prev_cd = Some(0.05_f32);
        let mut cd_impacts = Vec::new();
        // Tap 1: brisk inward to 0.10m, reverse at t = 0.05s.
        // Tap 2: brisk inward again, reverse at t = 0.116s (only 0.066s later -> MUST be gated!).
        // Tap 3: brisk inward again, reverse at t = 0.266s (0.216s after tap 1 -> MUST fire!).
        let tap_depths = [
            0.07, 0.09, 0.11, 0.10, // peak 1 at step 3 (t = 0.050s)
            0.08, 0.10, 0.12, 0.11, // peak 2 at step 7 (t = 0.117s, delta = 0.067s < 0.15s)
            0.10, 0.09, 0.08, 0.07, 0.06, 0.08, 0.10, 0.12, 0.11, // peak 3 at step 16 (t = 0.267s)
        ];
        for (idx, &d) in tap_depths.iter().enumerate() {
            let tel = step_corridor(d, &mut prev_cd, &mut hyst_cd);
            if tel.impact_impulse > 0.0 {
                cd_impacts.push(idx as f32 * dt);
            }
        }
        assert_eq!(
            cd_impacts.len(),
            2,
            "0.15s cooldown must suppress the 0.067s double-tap and allow the 0.217s third tap: {cd_impacts:?}"
        );
        assert!(
            cd_impacts[1] - cd_impacts[0] >= 0.149,
            "cooldown spacing violated: {cd_impacts:?}"
        );
    }

    // Regime 3: Hysteretic sliding foley debounce test.
    {
        let mut hyst = CorridorHysteresisState::default();
        let mut depth = 0.04_f32;
        let mut prev = Some(depth);

        // Accelerate past 0.06 m/s (0.14 m/s for 0.10s = 6 ticks) -> is_sliding == true.
        let mut became_sliding = false;
        for _ in 0..6 {
            depth += 0.14 * dt;
            let tel = step_corridor(depth, &mut prev, &mut hyst);
            if tel.is_sliding {
                became_sliding = true;
            }
        }
        assert!(became_sliding, "accelerating past 0.06 m/s must set is_sliding == true");

        // Dip speed to 0.02 m/s for 0.06s (< 0.12s grace period) -> MUST stay true with zero flicker!
        for i in 0..4 {
            depth += 0.02 * dt;
            let tel = step_corridor(depth, &mut prev, &mut hyst);
            assert!(
                tel.is_sliding,
                "brief 0.06s dip to 0.02 m/s must stay is_sliding == true (zero flicker at tick {i})"
            );
        }

        // Hold <= 0.01 m/s for 0.20s (12 ticks) -> cleanly transitions to is_sliding == false!
        let mut final_sliding = true;
        for _ in 0..12 {
            depth += 0.005 * dt;
            let tel = step_corridor(depth, &mut prev, &mut hyst);
            final_sliding = tel.is_sliding;
        }
        assert!(
            !final_sliding,
            "holding <= 0.01 m/s for 0.20s must cleanly transition is_sliding to false"
        );
    }
}

// ============================================================================
// Test 7: Staggered bilateral soft-tissue wave, soft clamp & volume-preserving squash
// ============================================================================
#[test]
fn staggered_bilateral_soft_tissue_wave_soft_clamp_and_volume_preserving_squash() {
    let left_id = resolve_bone_id("@role:aux.chest_l");
    let right_id = resolve_bone_id("@role:aux.chest_r");
    let down_id = resolve_bone_id("@role:aux.belly");

    let specs = vec![
        SpringBoneSpec {
            id: "left_pad".to_string(),
            bone: "@role:aux.chest_l".to_string(),
            target_role: None,
            freq_hz: 4.5,
            damping: 0.35,
            response: 0.4,
            max_offset_mm: 12.0,
            max_rot_deg: 12.0,
            gravity_bias: [0.0; 3],
            soft_clamp: true,
            squash_strength: 0.25,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("right_pad".to_string()),
            coupling_strength: 0.35,
            adaptive_damping: true,
        },
        SpringBoneSpec {
            id: "right_pad".to_string(),
            bone: "@role:aux.chest_r".to_string(),
            target_role: None,
            freq_hz: 4.5,
            damping: 0.35,
            response: 0.4,
            max_offset_mm: 12.0,
            max_rot_deg: 12.0,
            gravity_bias: [0.0; 3],
            soft_clamp: true,
            squash_strength: 0.25,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("left_pad".to_string()),
            coupling_strength: 0.35,
            adaptive_damping: true,
        },
        SpringBoneSpec {
            id: "downstream_pad".to_string(),
            bone: "@role:aux.belly".to_string(),
            target_role: None,
            freq_hz: 4.5,
            damping: 0.35,
            response: 0.4,
            max_offset_mm: 10.0,
            max_rot_deg: 10.0,
            gravity_bias: [0.0; 3],
            soft_clamp: true,
            squash_strength: 0.0,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: None,
            coupling_strength: 0.0,
            adaptive_damping: true,
        },
    ];

    let parent_poses = [(SKEL_HEAD, TransformPod::IDENTITY)];
    let mut rt = ActorSpringBoneRuntime::new();
    let dt = 1.0 / 240.0;

    // Queue staggered bilateral impact wave: left @ 0ms, right @ +20ms, downstream @ +45ms.
    let wave_imp = Vec3::new(0.18, 0.55, 0.12);
    rt.push_delayed_impulse(right_id, 0.020, Vec3::new(-0.18, 0.55, 0.12));
    rt.push_delayed_impulse(down_id, 0.045, Vec3::new(0.0, 0.48, -0.20));

    let mut peak_left = (0.0_f32, 0.0_f32);
    let mut peak_right = (0.0_f32, 0.0_f32);
    let mut peak_down = (0.0_f32, 0.0_f32);
    let mut saw_squash_deformation = false;

    for step in 0..72 {
        let t = step as f32 * dt;
        let immediate: &[(u16, Vec3)] = if step == 0 {
            &[(left_id, wave_imp)]
        } else {
            &[]
        };
        let ovs = rt.step(&specs, &parent_poses, immediate, dt);
        assert_eq!(ovs.len(), 3);

        for ov in &ovs {
            let disp = Vec3::from_array(ov.local_translation.expect("translation")).length();
            if ov.bone_id == left_id {
                assert!(disp < 0.012, "soft_clamp left must stay < 12mm, got {disp}");
                if disp > peak_left.0 {
                    peak_left = (disp, t);
                }
                let sc = ov.local_scale.expect("left_pad must emit local_scale");
                let vol = sc[0] * sc[1] * sc[2];
                assert!(
                    (vol - 1.0).abs() < 0.12,
                    "left_pad volume conservation violated: scale={sc:?}, vol={vol:.4}"
                );
                if (sc[1] - 1.0).abs() > 0.01 {
                    saw_squash_deformation = true;
                }
            } else if ov.bone_id == right_id {
                assert!(disp < 0.012, "soft_clamp right must stay < 12mm, got {disp}");
                if disp > peak_right.0 {
                    peak_right = (disp, t);
                }
                let sc = ov.local_scale.expect("right_pad must emit local_scale");
                let vol = sc[0] * sc[1] * sc[2];
                assert!(
                    (vol - 1.0).abs() < 0.12,
                    "right_pad volume conservation violated: scale={sc:?}, vol={vol:.4}"
                );
            } else if ov.bone_id == down_id {
                assert!(disp < 0.010, "soft_clamp downstream must stay < 10mm, got {disp}");
                assert!(
                    ov.local_scale.is_none(),
                    "downstream_pad with squash_strength=0 must emit None local_scale"
                );
                if disp > peak_down.0 {
                    peak_down = (disp, t);
                }
            }
        }
    }

    assert!(saw_squash_deformation, "squash oscillator must deform scale under impact");
    assert!(
        peak_left.0 > 0.002 && peak_right.0 > 0.002 && peak_down.0 > 0.002,
        "all 3 soft-tissue channels must visibly displace: L={peak_left:?}, R={peak_right:?}, D={peak_down:?}"
    );
    assert!(
        peak_left.1 < peak_right.1 && peak_right.1 < peak_down.1,
        "staggered peak arrival order must satisfy t_left < t_right < t_down: L={:.4}s, R={:.4}s, D={:.4}s",
        peak_left.1,
        peak_right.1,
        peak_down.1
    );

    // Hammer with repeated stacked impacts to verify asymptotic tanh soft-clamp stays strictly < max_offset_m.
    for _ in 0..20 {
        let ovs = rt.step(
            &specs,
            &parent_poses,
            &[
                (left_id, Vec3::new(1.8, 3.5, 1.0)),
                (right_id, Vec3::new(-1.8, 3.5, 1.0)),
                (down_id, Vec3::new(0.0, 3.2, -1.4)),
            ],
            1.0 / 60.0,
        );
        for ov in &ovs {
            let disp = Vec3::from_array(ov.local_translation.unwrap()).length();
            let limit = if ov.bone_id == down_id { 0.010 } else { 0.012 };
            assert!(
                disp < limit,
                "stacked impacts under soft_clamp must stay strictly < {limit}m, got {disp:.6}m"
            );
            if let Some(sc) = ov.local_scale {
                let vol = sc[0] * sc[1] * sc[2];
                assert!(
                    (vol - 1.0).abs() < 0.12,
                    "stacked-impact volume conservation violated: scale={sc:?}, vol={vol:.4}"
                );
            }
        }
    }

    // Settle for 3.0s with zero further impulses -> displacements & squash decay smoothly near zero.
    let settle_dt = 1.0 / 60.0;
    let mut final_ovs = Vec::new();
    for _ in 0..180 {
        final_ovs = rt.step(&specs, &parent_poses, &[], settle_dt);
    }
    for ov in &final_ovs {
        let disp = Vec3::from_array(ov.local_translation.unwrap()).length();
        assert!(
            disp < 2e-4,
            "after 3.0s settle bone {} displacement must decay near zero, got {disp:.6}m",
            ov.bone_id
        );
        if let Some(sc) = ov.local_scale {
            for axis_scale in sc {
                assert!(
                    (axis_scale - 1.0).abs() < 1e-3,
                    "after 3.0s settle squash scale must return near 1.0, got {sc:?}"
                );
            }
        }
    }
}

// ============================================================================
// Test 8: Deep-corridor surface bulge & strict corridor-owner isolation
// ============================================================================
#[test]
fn deep_corridor_surface_bulge_and_strict_corridor_owner_isolation() {
    let pack = parse_manifest_toml(
        r#"
schema_version = 1

[pack]
id = "backlot.test.owner-isolation"
name = "Deep Bulge & Corridor Owner Isolation"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]

[sockets.probe_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.028
compliance = 0.0

[sockets.corridor_in]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
kind = "corridor"
entry_radius_m = 0.030
min_depth_m = 0.0
max_depth_m = 0.20
compliance = 0.0

[[contact_drivers]]
id = "deep_bulge_driver"
target_role = "target"
source_socket = "corridor_in"
inputs = ["deep_bulge_factor"]
  [[contact_drivers.targets]]
  bone = "SKEL_Neck_1"
  channel = "pos_y_mm"
  source = "deep_bulge_factor"
  curve = [[0.0, 0.0], [1.0, 14.0]]
  clamp = [0.0, 18.0]

[[spring_bones]]
id = "cheek_l_spring"
bone = "@role:face.cheek_l"
freq_hz = 5.0
damping = 0.35
response = 0.4
max_offset_mm = 12.0
max_rot_deg = 10.0
soft_clamp = true
squash_strength = 0.20

[[spring_bones]]
id = "cheek_r_spring"
bone = "@role:face.cheek_r"
freq_hz = 5.0
damping = 0.35
response = 0.4
max_offset_mm = 12.0
max_rot_deg = 10.0
soft_clamp = true
squash_strength = 0.20

[[spring_bones]]
id = "lip_lower_spring"
bone = "@role:face.lip_lower"
freq_hz = 5.5
damping = 0.38
response = 0.4
max_offset_mm = 10.0
max_rot_deg = 10.0
soft_clamp = true

[[scenes]]
id = "bulge_isolation"
display_name = "Deep Bulge & Isolation"
entry_node = "stroke"
[scenes.approach]
capture_radius_m = 2.0
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "stroke"
duration_sec = 4.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_tip"
  target_bone = "corridor_in"
  min_depth_m = 0.0
  max_depth_m = 0.20
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@iso"
  anim_clip = "stroke"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#,
    )
    .expect("parse owner-isolation manifest");

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);
    let skel = SkeletonMetrics::preset_average();

    let init_root = TransformPod::from_glam(Vec3::new(0.0, -0.75, 0.0), Quat::IDENTITY);
    let targ_root = TransformPod::IDENTITY;
    let h_init = bridge.spawn_actor(1, init_root, skel, false);
    let h_targ = bridge.spawn_actor(2, targ_root, skel, false);

    let targ_bones = default_biped_bones(targ_root, skel);
    let head_pos = bone_tf(&targ_bones, SKEL_HEAD).position_vec3();
    bridge.set_actor_bones(h_targ, targ_bones);

    let set_probe_depth = |bridge: &mut MockBridge, depth_m: f32| {
        let mut init_bones = default_biped_bones(init_root, skel);
        for (id, tf) in &mut init_bones {
            if *id == SKEL_R_HAND {
                *tf = TransformPod::from_glam(
                    head_pos + Vec3::new(0.0, depth_m, 0.0),
                    Quat::IDENTITY,
                );
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
    };

    // Start at shallow depth (10% = 0.02m).
    set_probe_depth(&mut bridge, 0.02);

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("backlot.test.owner-isolation:bulge_isolation"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start bulge_isolation");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let driver_clip_hash = hash_canonical_str("__backlot_reactive_drivers:clip");
    let spring_clip_hash = hash_canonical_str("__backlot_spring_bones:clip");
    let cheek_l_id = resolve_bone_id("@role:face.cheek_l");
    let cheek_r_id = resolve_bone_id("@role:face.cheek_r");

    let mut world = WorldSnapshot::with_capacity(2, 48, 1, 1);
    let mut cmds = Vec::new();

    let mut shallow_bulge_checked = false;
    let mut deep_bulge_peak = 0.0_f32;
    let mut target_driver_bulge_peak_mm = 0.0_f32;
    let mut target_cheek_l_peak_mm = 0.0_f32;
    let mut target_cheek_r_peak_mm = 0.0_f32;
    let mut initiator_cheek_l_peak_mm = 0.0_f32;
    let mut initiator_cheek_r_peak_mm = 0.0_f32;
    let mut saw_impact = false;

    // 36 ticks @ 60 Hz:
    //  0..4:   shallow hold at 0.02m (10% depth)
    //  4..16:  brisk inward sweep 0.02m -> 0.18m (90% depth, ~0.80 m/s)
    //  16..20: turnaround & withdrawal (triggers peak-depth staggered impact wave!)
    //  20..36: dwell while +20ms / +45ms delayed bilateral impulses fire and oscillate.
    for tick in 1..=36u64 {
        let depth = match tick {
            1..=4 => 0.02,
            5..=16 => 0.02 + ((tick - 4) as f32 / 12.0) * 0.16,
            17..=20 => 0.18 - ((tick - 16) as f32 / 4.0) * 0.06,
            _ => 0.12,
        };
        set_probe_depth(&mut bridge, depth);
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;

        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);

        if let Some(tel) = runner.corridor_telemetry(sid, "corridor_in") {
            if tick <= 4 {
                shallow_bulge_checked = true;
                assert_eq!(
                    tel.deep_bulge_factor, 0.0,
                    "at shallow 10% depth deep_bulge_factor must be 0.0"
                );
            }
            deep_bulge_peak = deep_bulge_peak.max(tel.deep_bulge_factor);
            if tel.impact_impulse > 0.0 {
                saw_impact = true;
            }
        }

        for cmd in &cmds {
            if let SceneCommand::ApplyBonePoseOverrides {
                actor,
                clip_hash,
                overrides,
                ..
            } = cmd
            {
                if *clip_hash == driver_clip_hash {
                    assert_ne!(
                        *actor, h_init,
                        "target-scoped deep_bulge driver must NEVER emit for initiator"
                    );
                    if *actor == h_targ {
                        for ov in overrides {
                            if ov.bone_id == SKEL_NECK_1 {
                                if let Some(tr) = ov.local_translation {
                                    let y_mm = tr[1] * 1000.0;
                                    if tick <= 4 {
                                        assert!(
                                            y_mm.abs() < 1e-5,
                                            "shallow depth must emit 0mm neck bulge, got {y_mm}"
                                        );
                                    }
                                    target_driver_bulge_peak_mm =
                                        target_driver_bulge_peak_mm.max(y_mm);
                                }
                            }
                        }
                    }
                } else if *clip_hash == spring_clip_hash {
                    for ov in overrides {
                        let disp_mm = ov
                            .local_translation
                            .map(|t| Vec3::from_array(t).length() * 1000.0)
                            .unwrap_or(0.0);
                        if *actor == h_targ {
                            if ov.bone_id == cheek_l_id {
                                target_cheek_l_peak_mm = target_cheek_l_peak_mm.max(disp_mm);
                            } else if ov.bone_id == cheek_r_id {
                                target_cheek_r_peak_mm = target_cheek_r_peak_mm.max(disp_mm);
                            }
                        } else if *actor == h_init {
                            if ov.bone_id == cheek_l_id {
                                initiator_cheek_l_peak_mm = initiator_cheek_l_peak_mm.max(disp_mm);
                            } else if ov.bone_id == cheek_r_id {
                                initiator_cheek_r_peak_mm = initiator_cheek_r_peak_mm.max(disp_mm);
                            }
                        }
                    }
                }
            }
        }

        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    assert!(shallow_bulge_checked);
    assert!(saw_impact, "brisk 10%->90% stroke reversal must fire impact_impulse");
    assert!(
        deep_bulge_peak > 0.35,
        "deep 90% insertion must ramp deep_bulge_factor > 0.35, got {deep_bulge_peak:.4}"
    );
    assert!(
        target_driver_bulge_peak_mm > 5.0,
        "target deep_bulge contact driver must deform surface strongly, got {target_driver_bulge_peak_mm:.2}mm"
    );
    assert!(
        target_cheek_l_peak_mm > 1.0 && target_cheek_r_peak_mm > 1.0,
        "target facial spring bones must react to corridor recoil & staggered wave: L={target_cheek_l_peak_mm:.3}mm, R={target_cheek_r_peak_mm:.3}mm"
    );
    assert!(
        initiator_cheek_l_peak_mm < 1e-4 && initiator_cheek_r_peak_mm < 1e-4,
        "initiator's own facial cheeks MUST NEVER receive corridor recoil/impact impulses! L={initiator_cheek_l_peak_mm:.6}mm, R={initiator_cheek_r_peak_mm:.6}mm"
    );
}

// ============================================================================
// Test 9: Extreme 5'0" Skinny vs 6'5" Heavy height mismatch & scale bounds conformance
// ============================================================================
#[test]
fn extreme_height_mismatch_5ft0_to_6ft5_and_scale_bounds_conformance() {
    let short_skinny = SkeletonMetrics::preset_5ft0();
    let tall_heavy = SkeletonMetrics::preset_6ft5();
    let height_delta_m =
        (tall_heavy.shoulder_height_mm as f32 - short_skinny.shoulder_height_mm as f32) / 1000.0;
    assert!(
        height_delta_m > 0.25,
        "5'0\" vs 6'5\" skeleton metrics must have substantial vertical mismatch ({height_delta_m:.3}m)"
    );

    let corridor = CorridorGeometry {
        entry_radius_m: 0.036,
        min_depth_m: 0.02,
        max_depth_m: 0.18,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 22.0,
    };
    let corridor_rot = Quat::from_rotation_z(35.0_f32.to_radians());
    let corridor_pos = Vec3::new(0.2, -0.3, 1.10);
    let corridor_world = TransformPod::from_glam(corridor_pos, corridor_rot);
    let corridor_inward = (corridor_rot * Vec3::Y).normalize();

    // Oblique 55-deg probe angle with extreme (+0.10m X, +0.42m Z) radial mismatch.
    let tilt = Quat::from_axis_angle((corridor_rot * Vec3::X).normalize(), 55.0_f32.to_radians());
    let probe_rot = (tilt * corridor_rot).normalize();
    let probe_axis = (probe_rot * Vec3::Y).normalize();

    for (probe_yield, corridor_yield) in [(1.0_f32, 0.0_f32), (0.5, 0.5), (0.25, 0.75)] {
        // 1. Engaged (depth = 0.08m): radial gap closes to < 1e-4m and cone aligns <= max_cone_deg + 1e-2.
        let engaged_tip = corridor_pos + corridor_rot * Vec3::new(0.10, 0.08, 0.42);
        let engaged_base = engaged_tip - probe_axis * 0.20;
        let input = CorridorSolveInput {
            corridor_world,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(engaged_base, probe_rot),
            probe_tip_world: engaged_tip,
            probe_radius_m: 0.020,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield,
            corridor_yield,
        };
        let out = solve_corridor_contact_extended(
            &input,
            &CorridorExtendedOptions {
                parent_scale: 1.0,
                ..Default::default()
            },
            None,
        )
        .base;

        let new_tip = engaged_tip + out.probe_position_correction_world;
        let new_corridor_pos = corridor_pos + out.corridor_position_correction_world;
        let residual_local = corridor_rot.inverse() * (new_tip - new_corridor_pos);
        let residual_radial = residual_local.x.hypot(residual_local.z);
        assert!(
            residual_radial < 1e-4,
            "yield ({probe_yield}, {corridor_yield}) must close +0.10m/+0.42m radial gap to <1e-4m, got {residual_radial:.6}m"
        );

        let p_mag = out.probe_position_correction_world.length();
        let c_mag = out.corridor_position_correction_world.length();
        let ratio = p_mag / (p_mag + c_mag).max(1e-6);
        assert!(
            (ratio - probe_yield).abs() < 1e-4,
            "yield split mismatch: expected {probe_yield}, got {ratio:.5}"
        );

        let corr_probe_axis = (out.probe_target_rot_world * Vec3::Y).normalize();
        let corr_inward = (out.corridor_target_rot_world * Vec3::Y).normalize();
        let residual_angle_deg = corr_probe_axis
            .dot(corr_inward)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        assert!(
            residual_angle_deg <= corridor.max_cone_deg + 1e-2,
            "yield ({probe_yield}, {corridor_yield}) residual cone angle must be <= {} deg, got {residual_angle_deg:.3} deg",
            corridor.max_cone_deg
        );

        // 2. Approach funnel (depth = -0.05m < 0): ZERO axial suction!
        let approach_tip = corridor_pos + corridor_rot * Vec3::new(0.10, -0.05, 0.42);
        let approach_base = approach_tip - corridor_inward * 0.20;
        let approach_in = CorridorSolveInput {
            corridor_world,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(approach_base, corridor_rot),
            probe_tip_world: approach_tip,
            probe_radius_m: 0.020,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield,
            corridor_yield,
        };
        let approach_out = solve_corridor_contact_extended(
            &approach_in,
            &CorridorExtendedOptions {
                parent_scale: 1.0,
                ..Default::default()
            },
            None,
        );
        let probe_corr_local =
            corridor_rot.inverse() * approach_out.base.probe_position_correction_world;
        let corr_corr_local =
            corridor_rot.inverse() * approach_out.base.corridor_position_correction_world;
        assert!(
            probe_corr_local.y.abs() < 1e-6 && corr_corr_local.y.abs() < 1e-6,
            "approach funnel (depth < 0) must NEVER apply axial suction: probe_y={}, corr_y={}",
            probe_corr_local.y,
            corr_corr_local.y
        );
        assert!(
            approach_out.approach_weight > 0.1 && approach_out.approach_weight < 1.0,
            "approach funnel weight must attenuate smoothly, got {}",
            approach_out.approach_weight
        );
    }

    // 3. parent_scale sweep [0.25, 0.5, 1.0, 2.0, 4.0] + extreme clamping [0.05, 10.0, -2.0, NaN].
    let base_strain = 0.020 / corridor.entry_radius_m;
    for &s in &[0.25_f32, 0.5, 1.0, 2.0, 4.0] {
        let deep_in = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
            probe_tip_world: Vec3::new(0.0, 2.0, 0.0),
            probe_radius_m: 0.020,
            chain: None,
            prev_depth_m: None,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let deep_out = solve_corridor_contact_extended(
            &deep_in,
            &CorridorExtendedOptions {
                parent_scale: s,
                ..Default::default()
            },
            None,
        )
        .base;
        assert!(
            (deep_out.clamped_depth_m - corridor.max_depth_m * s).abs() < 1e-5,
            "scale {s}: max depth must scale proportionally to {:.4}, got {:.4}",
            corridor.max_depth_m * s,
            deep_out.clamped_depth_m
        );

        let mid_d = 0.5 * (corridor.min_depth_m + corridor.max_depth_m) * s;
        let mid_in = CorridorSolveInput {
            probe_tip_world: Vec3::new(0.0, mid_d, 0.0),
            probe_base_world: TransformPod::from_glam(
                Vec3::new(0.0, mid_d - 0.15, 0.0),
                Quat::IDENTITY,
            ),
            ..deep_in.clone()
        };
        let mid_out = solve_corridor_contact_extended(
            &mid_in,
            &CorridorExtendedOptions {
                parent_scale: s,
                ..Default::default()
            },
            None,
        )
        .base;
        assert!(
            (mid_out.telemetry.radial_strain * s - base_strain).abs() < 1e-4,
            "scale {s}: radial_strain must scale inversely with parent_scale (got {}, expected {})",
            mid_out.telemetry.radial_strain,
            base_strain / s
        );

        let low_in = CorridorSolveInput {
            probe_tip_world: Vec3::new(0.0, 0.0005, 0.0),
            probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.15, 0.0), Quat::IDENTITY),
            ..deep_in
        };
        let low_out = solve_corridor_contact_extended(
            &low_in,
            &CorridorExtendedOptions {
                parent_scale: s,
                ..Default::default()
            },
            None,
        )
        .base;
        assert!(
            (low_out.clamped_depth_m - corridor.min_depth_m * s).abs() < 1e-5,
            "scale {s}: min depth must scale proportionally to {:.4}, got {:.4}",
            corridor.min_depth_m * s,
            low_out.clamped_depth_m
        );
    }

    // Extreme out-of-range scales clamp safely to [0.25, 4.0] (and invalid <= 0 / NaN fall back to 1.0).
    let probe_deep = CorridorSolveInput {
        corridor_world: TransformPod::IDENTITY,
        corridor: corridor.clone(),
        probe_base_world: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
        probe_tip_world: Vec3::new(0.0, 2.0, 0.0),
        probe_radius_m: 0.020,
        chain: None,
        prev_depth_m: None,
        dt: 1.0 / 60.0,
        probe_yield: 1.0,
        corridor_yield: 0.0,
    };
    let out_tiny = solve_corridor_contact_extended(
        &probe_deep,
        &CorridorExtendedOptions {
            parent_scale: 0.05,
            ..Default::default()
        },
        None,
    )
    .base;
    let out_huge = solve_corridor_contact_extended(
        &probe_deep,
        &CorridorExtendedOptions {
            parent_scale: 10.0,
            ..Default::default()
        },
        None,
    )
    .base;
    let out_neg = solve_corridor_contact_extended(
        &probe_deep,
        &CorridorExtendedOptions {
            parent_scale: -2.0,
            ..Default::default()
        },
        None,
    )
    .base;
    let out_nan = solve_corridor_contact_extended(
        &probe_deep,
        &CorridorExtendedOptions {
            parent_scale: f32::NAN,
            ..Default::default()
        },
        None,
    )
    .base;
    assert!((out_tiny.clamped_depth_m - corridor.max_depth_m * 0.25).abs() < 1e-5);
    assert!((out_huge.clamped_depth_m - corridor.max_depth_m * 4.0).abs() < 1e-5);
    assert!((out_neg.clamped_depth_m - corridor.max_depth_m).abs() < 1e-5);
    assert!((out_nan.clamped_depth_m - corridor.max_depth_m).abs() < 1e-5);
}

// ============================================================================
// Test 10: Adversarial 400-frame fuzzing (NaN, Inf, teleports, zero-length, extreme dt)
// ============================================================================
#[test]
fn adversarial_fuzz_nan_inf_teleports_and_extreme_dt_stability() {
    let mut rng = XorShift64(0xBAC1_0799_C0DE_5EED);
    let dts = [0.0_f32, 1.0 / 240.0, 1.0 / 60.0, 1.0 / 15.0, 0.5];

    let mut hyst = CorridorHysteresisState::default();
    let mut driver_rt = ContactDriverRuntime::new();
    let mut spring_rt = ActorSpringBoneRuntime::new();

    let spring_specs = vec![
        SpringBoneSpec {
            id: "fuzz_l".to_string(),
            bone: "@role:face.cheek_l".to_string(),
            target_role: None,
            freq_hz: 5.0,
            damping: 0.4,
            response: 0.6,
            max_offset_mm: 15.0,
            max_rot_deg: 12.0,
            gravity_bias: [0.0, 0.0, -0.5],
            soft_clamp: true,
            squash_strength: 0.30,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("fuzz_r".to_string()),
            coupling_strength: 0.5,
            adaptive_damping: true,
        },
        SpringBoneSpec {
            id: "fuzz_r".to_string(),
            bone: "@role:face.cheek_r".to_string(),
            target_role: None,
            freq_hz: 5.0,
            damping: 0.4,
            response: 0.6,
            max_offset_mm: 15.0,
            max_rot_deg: 12.0,
            gravity_bias: [0.0, 0.0, -0.5],
            soft_clamp: true,
            squash_strength: 0.30,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("fuzz_l".to_string()),
            coupling_strength: 0.5,
            adaptive_damping: true,
        },
    ];

    let drivers = vec![ContactDriverSpec {
        id: "fuzz_driver".to_string(),
        target_role: Some("target".to_string()),
        source_socket: Some("fuzz_corridor".to_string()),
        source_part: None,
        inputs: vec!["anticipated_radial_strain".to_string()],
        targets: vec![
            ContactDriverTargetSpec {
                bone: "@role:face.jaw".to_string(),
                channel: ContactDriverChannel::RotXDeg,
                source: Some("anticipated_radial_strain".to_string()),
                curve: vec![[0.0, 0.0], [1.0, 35.0]],
                scale_by: Some("deep_bulge_factor".to_string()),
                gain: 1.0,
                clamp: Some([0.0, 45.0]),
                spring_freq_hz: Some(6.0),
                damping: Some(0.5),
            },
            ContactDriverTargetSpec {
                bone: "@role:face.lip_lower".to_string(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("grip_offset_mm".to_string()),
                curve: vec![[-25.0, -15.0], [25.0, 15.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-20.0, 20.0]),
                spring_freq_hz: Some(8.0),
                damping: Some(0.6),
            },
            ContactDriverTargetSpec {
                bone: "effort_expr".to_string(),
                channel: ContactDriverChannel::ExpressionWeight,
                source: Some("rub_intensity".to_string()),
                curve: vec![[0.0, 0.0], [1.0, 1.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 1.0]),
                spring_freq_hz: None,
                damping: None,
            },
        ],
    }];

    let fuzz_scalar = |rng: &mut XorShift64, lo: f32, hi: f32, poison_pct: f32| -> f32 {
        let p = rng.next_f32();
        if p < poison_pct * 0.4 {
            f32::NAN
        } else if p < poison_pct * 0.7 {
            f32::INFINITY
        } else if p < poison_pct {
            f32::NEG_INFINITY
        } else {
            rng.range(lo, hi)
        }
    };

    let cheek_l_id = resolve_bone_id("@role:face.cheek_l");
    let mut prev_depth: Option<f32> = None;
    let mut head_pos = Vec3::ZERO;
    let mut locked_id: Option<String> = None;

    for frame in 0..400usize {
        let dt = if frame % 37 == 0 {
            f32::NAN
        } else if frame % 41 == 0 {
            -0.05
        } else {
            dts[(rng.next_u64() as usize) % dts.len()]
        };

        let poison = if frame % 5 == 0 { 0.35 } else { 0.05 };
        let teleport = frame % 23 == 0;
        if teleport {
            head_pos += Vec3::new(5.0, -5.0, 0.0);
        } else {
            head_pos += Vec3::new(
                rng.range(-0.02, 0.02),
                rng.range(-0.02, 0.02),
                rng.range(-0.01, 0.01),
            );
        }

        let corr_pos = if frame % 19 == 0 {
            Vec3::new(f32::NAN, f32::INFINITY, f32::NEG_INFINITY)
        } else {
            head_pos
        };
        let corr_rot = Quat::from_euler(
            glam::EulerRot::XYZ,
            fuzz_scalar(&mut rng, -1.5, 1.5, poison * 0.5),
            fuzz_scalar(&mut rng, -1.5, 1.5, poison * 0.5),
            fuzz_scalar(&mut rng, -PI, PI, poison * 0.5),
        );
        let probe_base_pos = if frame % 17 == 0 {
            corr_pos + Vec3::new(5.0, 0.0, 0.0)
        } else {
            Vec3::new(
                fuzz_scalar(&mut rng, -0.5, 0.5, poison) + head_pos.x,
                fuzz_scalar(&mut rng, -0.5, 0.5, poison) + head_pos.y,
                fuzz_scalar(&mut rng, -0.5, 0.5, poison) + head_pos.z,
            )
        };
        // Periodically inject exact zero-length probe (`probe_tip == probe_base`).
        let probe_tip_pos = if frame % 11 == 0 {
            probe_base_pos
        } else {
            Vec3::new(
                fuzz_scalar(&mut rng, -0.2, 0.2, poison) + head_pos.x,
                fuzz_scalar(&mut rng, -0.15, 0.30, poison) + head_pos.y,
                fuzz_scalar(&mut rng, -0.2, 0.2, poison) + head_pos.z,
            )
        };

        let corridor = CorridorGeometry {
            entry_radius_m: fuzz_scalar(&mut rng, -0.02, 0.08, poison),
            min_depth_m: fuzz_scalar(&mut rng, -0.05, 0.05, poison),
            max_depth_m: fuzz_scalar(&mut rng, 0.0, 0.25, poison),
            curve_bend_deg: [
                fuzz_scalar(&mut rng, -45.0, 45.0, poison),
                fuzz_scalar(&mut rng, -45.0, 45.0, poison),
            ],
            max_cone_deg: rng.range(5.0, 60.0),
        };
        let wps = vec![
            DepthWaypoint {
                depth_m: 0.0,
                bone: None,
                offset_local: [0.0, 0.0, 0.0],
                tangent_local: Some([0.0, 1.0, 0.0]),
                radius_m: Some(fuzz_scalar(&mut rng, 0.01, 0.05, poison)),
                corner_smoothing: Some(fuzz_scalar(&mut rng, -0.5, 2.5, poison)),
                pre_resolved_corridor_local: true,
            },
            DepthWaypoint {
                depth_m: fuzz_scalar(&mut rng, 0.02, 0.20, poison),
                bone: None,
                offset_local: [
                    fuzz_scalar(&mut rng, -0.06, 0.06, poison),
                    fuzz_scalar(&mut rng, 0.02, 0.20, poison),
                    fuzz_scalar(&mut rng, -0.06, 0.06, poison),
                ],
                tangent_local: None,
                radius_m: Some(fuzz_scalar(&mut rng, 0.01, 0.05, poison)),
                corner_smoothing: Some(fuzz_scalar(&mut rng, 0.0, 1.9, poison)),
                pre_resolved_corridor_local: true,
            },
        ];

        let chain = ChainProbeGeometry {
            chain_bone_ids: vec![100, 101, 102, 103],
            segment_radii_m: vec![0.024, fuzz_scalar(&mut rng, 0.01, 0.03, poison), 0.018, 0.014],
            max_bend_per_joint_deg: fuzz_scalar(&mut rng, 0.0, 25.0, poison),
            segment_lengths_m: vec![0.04, 0.04, 0.04, 0.04],
            bend_cone_range_deg: fuzz_scalar(&mut rng, 0.0, 20.0, poison),
        };

        let solve_in = CorridorSolveInput {
            corridor_world: TransformPod {
                position: corr_pos.to_array(),
                rotation: corr_rot.to_array(),
            },
            corridor: corridor.clone(),
            probe_base_world: TransformPod {
                position: probe_base_pos.to_array(),
                rotation: Quat::IDENTITY.to_array(),
            },
            probe_tip_world: probe_tip_pos,
            probe_radius_m: fuzz_scalar(&mut rng, -0.01, 0.06, poison),
            chain: Some(chain),
            prev_depth_m: prev_depth,
            dt,
            probe_yield: fuzz_scalar(&mut rng, -1.0, 2.0, poison),
            corridor_yield: fuzz_scalar(&mut rng, -1.0, 2.0, poison),
        };
        let opts = CorridorExtendedOptions {
            waypoints: &wps,
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: fuzz_scalar(&mut rng, 5.0, 45.0, poison),
                hold_aim_angle_deg: fuzz_scalar(&mut rng, 15.0, 70.0, poison),
                approach_angle_deg: Some(fuzz_scalar(&mut rng, 60.0, 140.0, poison)),
            }),
            hand_grip: Some(HandGripConformingConfig {
                stroke_drag: fuzz_scalar(&mut rng, -0.2, 1.5, poison),
                stroke_follow_through: fuzz_scalar(&mut rng, -0.2, 1.5, poison),
                max_offset_m: fuzz_scalar(&mut rng, -0.01, 0.08, poison),
            }),
            biomechanics: Some(CorridorBiomechanics {
                firmness: fuzz_scalar(&mut rng, -0.2, 1.2, poison),
                friction: fuzz_scalar(&mut rng, -0.2, 1.2, poison),
                responsiveness: fuzz_scalar(&mut rng, -0.2, 1.2, poison),
            }),
            parent_scale: fuzz_scalar(&mut rng, -1.0, 6.0, poison),
            probe_axis_world: if frame % 7 == 0 {
                Some(Vec3::new(
                    fuzz_scalar(&mut rng, -1.0, 1.0, poison),
                    fuzz_scalar(&mut rng, -1.0, 1.0, poison),
                    fuzz_scalar(&mut rng, -1.0, 1.0, poison),
                ))
            } else {
                None
            },
            probe_segment_radii_m: &[],
            corridor_sdf: None,
        };

        let ext = solve_corridor_contact_extended(&solve_in, &opts, Some(&mut hyst));
        let tag = format!("frame {frame}");
        assert_vec3_finite(ext.base.probe_position_correction_world, &tag);
        assert_vec3_finite(ext.base.corridor_position_correction_world, &tag);
        assert_quat_finite(ext.base.probe_target_rot_world, &tag);
        assert_quat_finite(ext.base.corridor_target_rot_world, &tag);
        assert!(ext.base.clamped_depth_m.is_finite());
        assert!(ext.approach_weight.is_finite());
        assert!(ext.effective_cone_limit_deg.is_finite());
        assert_vec3_finite(ext.hand_grip.grip_offset_world, &tag);
        assert!(ext.hand_grip.drag_offset_m.is_finite());
        assert!(ext.hand_grip.follow_through_offset_m.is_finite());
        assert_telemetry_finite(&ext.base.telemetry, &tag);
        for ov in &ext.base.chain_bone_overrides {
            assert_override_finite(ov, &tag);
        }
        prev_depth = if frame % 29 == 0 {
            Some(f32::NAN)
        } else {
            Some(ext.base.telemetry.depth_m)
        };

        // Fuzz `select_best_corridor`.
        let cands = [
            CorridorCandidate {
                id: "fuzz_a",
                corridor_world: solve_in.corridor_world,
                corridor: corridor.clone(),
                approach_angle_deg: fuzz_scalar(&mut rng, 0.0, 180.0, poison),
                aim_angle_deg: fuzz_scalar(&mut rng, 0.0, 90.0, poison),
                hold_aim_angle_deg: fuzz_scalar(&mut rng, 0.0, 120.0, poison),
            },
            CorridorCandidate {
                id: "fuzz_b",
                corridor_world: TransformPod::from_glam(head_pos + Vec3::new(0.05, 0.0, 0.0), Quat::IDENTITY),
                corridor,
                approach_angle_deg: 100.0,
                aim_angle_deg: 25.0,
                hold_aim_angle_deg: 40.0,
            },
        ];
        let sel_cfg = CorridorSelectionConfig {
            detection_angle_deg: fuzz_scalar(&mut rng, 20.0, 180.0, poison),
            detection_margin_m: fuzz_scalar(&mut rng, -0.05, 0.20, poison),
            aim_weight: fuzz_scalar(&mut rng, -1.0, 5.0, poison),
            lock_bonus: fuzz_scalar(&mut rng, -0.5, 1.0, poison),
        };
        let sel = select_best_corridor(
            solve_in.probe_base_world,
            probe_tip_pos,
            opts.probe_axis_world,
            &cands,
            locked_id.as_deref(),
            &sel_cfg,
        );
        assert!(sel.score.is_finite() && sel.aim_angle_deg.is_finite() && sel.approach_angle_deg.is_finite() && sel.depth_m.is_finite());
        locked_id = sel.selected_id;

        // Fuzz `ContactDriverRuntime`.
        let mut tel_map = BTreeMap::new();
        let mut drv_tel = ext.base.telemetry.clone();
        if frame % 13 == 0 {
            drv_tel.anticipated_radial_strain = f32::NAN;
            drv_tel.deep_bulge_factor = f32::INFINITY;
            drv_tel.stroke_drag_m = f32::NEG_INFINITY;
        }
        tel_map.insert("fuzz_corridor".to_string(), drv_tel);
        let eval = driver_rt.evaluate_for_role(Some("target"), &drivers, &tel_map, &BTreeMap::new(), dt);
        for ov in &eval.bone_overrides {
            assert_override_finite(ov, &tag);
        }
        for (_, w) in &eval.expression_weights {
            assert!(w.is_finite() && (0.0..=1.0).contains(w));
        }

        // Fuzz `ActorSpringBoneRuntime`.
        if frame % 9 == 0 {
            spring_rt.push_delayed_impulse(
                cheek_l_id,
                fuzz_scalar(&mut rng, -0.05, 0.05, poison),
                Vec3::new(
                    fuzz_scalar(&mut rng, -3.0, 3.0, poison),
                    fuzz_scalar(&mut rng, -3.0, 3.0, poison),
                    fuzz_scalar(&mut rng, -3.0, 3.0, poison),
                ),
            );
        }
        let pose_in = TransformPod::from_glam(
            if frame % 31 == 0 {
                Vec3::new(f32::NAN, 0.0, f32::INFINITY)
            } else {
                head_pos
            },
            Quat::IDENTITY,
        );
        let imp_vec = Vec3::new(
            fuzz_scalar(&mut rng, -2.0, 2.0, poison),
            fuzz_scalar(&mut rng, -2.0, 2.0, poison),
            fuzz_scalar(&mut rng, -2.0, 2.0, poison),
        );
        let sp_ovs = spring_rt.step(&spring_specs, &[(SKEL_HEAD, pose_in)], &[(cheek_l_id, imp_vec)], dt);
        for ov in &sp_ovs {
            assert_override_finite(ov, &tag);
        }
    }

    // Dedicated instant 5.0m teleport recovery assertion: zero velocity spike on teleport + next frame!
    let mut tp_rt = ActorSpringBoneRuntime::new();
    let tp_bone_id = resolve_bone_id("@role:aux.chest_l");
    let tp_specs = vec![SpringBoneSpec {
        id: "tp_pad".to_string(),
        bone: "@role:aux.chest_l".to_string(),
        target_role: None,
        freq_hz: 5.0,
        damping: 0.4,
        response: 0.5,
        max_offset_mm: 15.0,
        max_rot_deg: 12.0,
        gravity_bias: [0.0; 3],
        soft_clamp: true,
        squash_strength: 0.25,
        squash_freq_hz: 5.0,
        squash_damping: 0.30,
        coupled_with: None,
        coupling_strength: 0.0,
        adaptive_damping: true,
    }];
    let dt60 = 1.0 / 60.0;
    // Excite spring at origin first.
    let _ = tp_rt.step(
        &tp_specs,
        &[(tp_bone_id, TransformPod::IDENTITY)],
        &[(tp_bone_id, Vec3::new(0.5, 0.8, 0.2))],
        dt60,
    );
    let active = tp_rt.step(&tp_specs, &[(tp_bone_id, TransformPod::IDENTITY)], &[], dt60);
    assert!(
        Vec3::from_array(active[0].local_translation.unwrap()).length() > 0.002,
        "spring must be excited prior to teleport test"
    );

    // Instant 5.0m teleport: displacement & squash MUST reset cleanly on teleport tick AND next tick!
    let teleported_pose = TransformPod::from_glam(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY);
    let on_tp = tp_rt.step(&tp_specs, &[(tp_bone_id, teleported_pose)], &[], dt60);
    let after_tp = tp_rt.step(&tp_specs, &[(tp_bone_id, teleported_pose)], &[], dt60);
    for (phase, ovs) in [("on_teleport", &on_tp), ("after_teleport", &after_tp)] {
        let disp = Vec3::from_array(ovs[0].local_translation.unwrap()).length();
        let sc = ovs[0].local_scale.unwrap();
        assert!(
            disp < 1e-5,
            "{phase}: 5.0m teleport must produce zero displacement spike, got {disp:.6}m"
        );
        assert!(
            (sc[0] - 1.0).abs() < 1e-5 && (sc[1] - 1.0).abs() < 1e-5,
            "{phase}: 5.0m teleport must reset squash cleanly, got {sc:?}"
        );
    }
}

// ============================================================================
// Test 11: End-to-end Frontier Tonic Care showcase lifecycle & clean teardown
// ============================================================================
#[test]
fn end_to_end_tonic_care_full_lifecycle_corridor_soft_tissue_and_clean_teardown() {
    let pack_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
    assert!(
        pack_dir.is_dir(),
        "tonic-care showcase pack directory must exist at {}",
        pack_dir.display()
    );

    let loaded = load_packs_from_dir(&pack_dir).expect("load tonic-care pack");
    assert_eq!(loaded.packs.len(), 1);
    let pack = &loaded.packs[0];
    assert_eq!(pack.pack.id, "backlot.poc.tonic-care");

    let mut clips = BclipLibrary::new();
    let clips_dir = pack.assets.clips_dir.as_deref().unwrap_or("clips");
    let clip_count = clips
        .load_dir_for_pack(&pack.pack.id, &pack_dir, clips_dir)
        .expect("load tonic-care .bclip files");
    assert!(
        clip_count >= 2,
        "expected >= 2 tonic-care .bclip files, loaded {clip_count}"
    );

    let mut bridge = MockBridge::new(1.0 / 60.0);
    for scene in &pack.scenes {
        for node in &scene.nodes {
            for clip_spec in &node.clips {
                if let Some(rel) = clip_spec.bclip_path.as_deref() {
                    if let Some(bclip) = clips.get_for_pack(Some(&pack.pack.id), rel) {
                        if bclip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                            let clip_hash = if clip_spec.anim_clip.is_empty() {
                                hash_canonical_str(rel)
                            } else {
                                joaat(&clip_spec.anim_clip) as u64
                            };
                            bridge.register_tpose_clip(clip_hash);
                        }
                    }
                }
            }
        }
    }

    let skel = SkeletonMetrics::preset_average();
    // Spawn 1.80m apart (> capture_radius_m = 1.25m) facing each other in z_up_rh (-Y forward)
    // so Stage 1 Approaching walks initiator smoothly in to target.
    let h_init = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::new(0.0, 1.80, 0.0), Quat::IDENTITY),
        skel,
        true,
    );
    let h_targ = bridge.spawn_actor(
        2,
        TransformPod::from_glam(
            Vec3::new(0.0, 0.0, 0.0),
            Quat::from_rotation_z(std::f32::consts::PI),
        ),
        skel,
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&loaded.packs, &mut init_cmds);
    let mut runner = SceneRunner::new(4);

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let scene_hash = hash_canonical_str("backlot.poc.tonic-care:tonic_care_feed");
    let sid = runner
        .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
        .expect("start tonic_care_feed");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
    let mut cmds = Vec::new();
    let mut tick = 1u64;

    let mut saw_approaching = false;
    let mut entered_playing = false;
    let mut playing_frames = 0usize;

    let mut saw_entry_contact = false;
    let mut saw_anticipated_strain = false;
    let mut min_probe_r = f32::INFINITY;
    let mut max_probe_r = 0.0_f32;
    let mut max_depth_seen = f32::NEG_INFINITY;
    let mut min_radial_seen = f32::INFINITY;
    let mut max_strain_seen = 0.0_f32;
    let mut target_facial_jaw_batches = 0usize;
    let mut target_facial_lip_batches = 0usize;
    let mut target_facial_cheek_batches = 0usize;
    let mut target_deform_field_ticks = 0usize;
    let mut saw_attach_prop = false;

    let facial_clip_hash = hash_canonical_str("__backlot_anatomical_facial:clip");
    let jaw_id = resolve_bone_id("@role:face.jaw");
    let lip_up_id = resolve_bone_id("@role:face.lip_upper");
    let lip_lo_id = resolve_bone_id("@role:face.lip_lower");
    let cheek_lo_l_id = resolve_bone_id("@role:face.cheek_lower_l");
    let cheek_lo_r_id = resolve_bone_id("@role:face.cheek_lower_r");
    let bottle_hash = hash_canonical_str("p_bottlemedicine01x");

    // Allow up to 180 ticks for Stage 1 approach + 240 ticks (4.0s @ 60 Hz) of Playing.
    while playing_frames < 240 && tick <= 500 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.attached_props.clear();
        // Provide live RAGE `GET_MODEL_DIMENSIONS` equivalent for `p_bottlemedicine01x`
        // (body radius 0.034m, height 0.218m -> half-extents [0.034, 0.033, 0.109]).
        world
            .attached_props
            .push(AttachedPropSnapshot::from_half_extents(
                h_init,
                bottle_hash,
                SKEL_R_HAND,
                [0.034, 0.033, 0.109],
            ));

        cmds.clear();
        runner.tick_with_clips(&world, &mut manager, &TestActorCtx, None, Some(&clips), &mut cmds);

        match runner.scene_phase(sid) {
            Some(ScenePhase::Approaching { .. }) => saw_approaching = true,
            Some(ScenePhase::Playing) => {
                entered_playing = true;
                playing_frames += 1;
            }
            _ => {}
        }

        if let Some(tel) = runner.corridor_telemetry(sid, "mouth_entry") {
            assert_telemetry_finite(&tel, &format!("tonic-care tick {tick}"));
            max_depth_seen = max_depth_seen.max(tel.depth_m);
            min_radial_seen = min_radial_seen.min(tel.radial_offset_m[0].hypot(tel.radial_offset_m[1]));
            max_strain_seen = max_strain_seen.max(tel.anticipated_radial_strain);
            if tel.entry_contact {
                saw_entry_contact = true;
            }
            if tel.anticipated_radial_strain > 0.05 {
                saw_anticipated_strain = true;
            }
            if tel.effective_probe_radius_m > 0.0 {
                min_probe_r = min_probe_r.min(tel.effective_probe_radius_m);
                max_probe_r = max_probe_r.max(tel.effective_probe_radius_m);
            }
        }

        if runner
            .active_deform_buffer()
            .primitives_for_actor(h_targ)
            .iter()
            .any(|p| (p.region_mask & DEFORM_REGION_HEAD_FACE) != 0)
        {
            target_deform_field_ticks += 1;
        }

        for cmd in &cmds {
            match cmd {
                SceneCommand::AttachProp { actor, .. } if *actor == h_init => {
                    saw_attach_prop = true;
                }
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    weight,
                    ..
                } => {
                    assert!(weight.is_finite(), "override weight non-finite at tick {tick}");
                    for ov in overrides {
                        assert_override_finite(ov, &format!("tonic-care tick {tick}"));
                    }
                    if *actor == h_targ && *clip_hash == facial_clip_hash && !overrides.is_empty() {
                        for ov in overrides {
                            assert!(
                                ov.local_scale.is_none(),
                                "WS4 anatomical facial override must preserve hard unity scale invariant"
                            );
                        }
                        if overrides.iter().any(|o| o.bone_id == jaw_id) {
                            target_facial_jaw_batches += 1;
                        }
                        if overrides
                            .iter()
                            .any(|o| o.bone_id == lip_up_id || o.bone_id == lip_lo_id)
                        {
                            target_facial_lip_batches += 1;
                        }
                        if overrides
                            .iter()
                            .any(|o| o.bone_id == cheek_lo_l_id || o.bone_id == cheek_lo_r_id)
                        {
                            target_facial_cheek_batches += 1;
                        }
                    }
                }
                SceneCommand::SetSixDofEffector {
                    target_world,
                    target_rot,
                    position_weight,
                    orientation_weight,
                    ..
                } => {
                    assert!(target_world.iter().all(|v| v.is_finite()));
                    if let Some(q) = target_rot {
                        assert!(q.iter().all(|v| v.is_finite()));
                    }
                    assert!(position_weight.is_finite() && orientation_weight.is_finite());
                }
                _ => {}
            }
        }

        bridge.execute_commands(tick, &stamp(tick, &cmds));
        // Emulate the live RAGE Stage-2 6-DoF effector IK pass on initiator's skeleton so
        // next frame's WorldSnapshot reflects closed-loop hand-to-mouth corridor alignment.
        if let Some(eff_map) = bridge.actor_six_dof_effectors(h_init) {
            if !eff_map.is_empty() {
                let effectors: Vec<EffectorTarget> = eff_map
                    .iter()
                    .map(|(&bone_id, eff)| EffectorTarget {
                        source_bone_id: bone_id,
                        source_offset_local: Vec3::from_array(eff.source_offset_local),
                        source_rot_local: Quat::from_array(eff.source_rot_local).normalize(),
                        target_world: Vec3::from_array(eff.target_world),
                        target_rot: eff.target_rot.map(|q| Quat::from_array(q).normalize()),
                        position_weight: eff.position_weight,
                        orientation_weight: eff.orientation_weight,
                        align_mode: EffectorAlignMode::from_u8(eff.align_mode)
                            .unwrap_or(EffectorAlignMode::PositionOnly),
                    })
                    .collect();
                let mut post_snap = WorldSnapshot::with_capacity(4, 64, 2, 2);
                bridge.capture_snapshot(tick, &mut post_snap);
                if let Some(init_actor) = post_snap.actors.iter().find(|a| a.handle == h_init) {
                    let fk_bones = post_snap.bones_for(init_actor);
                    let ik_res = solve_multi_chain_ik(
                        init_actor.root,
                        init_actor.skeleton,
                        fk_bones,
                        &effectors,
                        &MultiChainIkConfig::default(),
                    );
                    bridge.set_actor_bones(h_init, ik_res.bones);
                }
            }
        }
        tick += 1;
    }

    assert!(saw_approaching, "1.80m spawn must exercise Stage 1 Approaching");
    assert!(entered_playing && playing_frames == 240, "must complete full 4.0s (240 frames) in Playing, got {playing_frames}");
    assert!(saw_attach_prop, "tonic_care_feed must emit AttachProp for p_bottlemedicine01x");
    assert!(
        saw_anticipated_strain,
        "mouth_entry corridor must emit positive anticipated_radial_strain"
    );
    assert!(
        saw_entry_contact,
        "mouth_entry corridor must achieve live entry_contact during the 4s feed loop (max_depth={max_depth_seen:.4}m, min_radial={min_radial_seen:.4}m, max_ant_strain={max_strain_seen:.4}, min_r={min_probe_r:.4}, max_r={max_probe_r:.4})"
    );
    assert!(
        min_probe_r >= 0.011 && max_probe_r <= 0.036 && max_probe_r > min_probe_r + 1e-4,
        "tapered bottle radius must interpolate cleanly between cap (0.012m) and shoulder/body (0.034m): min={min_probe_r:.5}m, max={max_probe_r:.5}m"
    );
    assert!(
        target_facial_jaw_batches > 30,
        "target @role:face.jaw overrides must emit actively throughout feeding, got {target_facial_jaw_batches}"
    );
    assert!(
        target_facial_lip_batches > 30,
        "target @role:face.lip_upper/lower overrides must emit actively throughout feeding, got {target_facial_lip_batches}"
    );
    assert!(
        target_facial_cheek_batches > 10,
        "target distributed cheek overrides must emit actively throughout feeding, got {target_facial_cheek_batches}"
    );
    assert!(
        target_deform_field_ticks > 30,
        "target head/face Tier 2 DeformField primitives must emit actively, got {target_deform_field_ticks}"
    );

    // Clean graceful teardown via stop_scene_graceful + drain fading releases to completion!
    let mut stop_cmds = Vec::new();
    assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&world), &mut stop_cmds));
    assert_eq!(runner.active_count(), 0, "scene must leave active table immediately on stop");
    assert!(
        stop_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::DetachProp { actor, scene, .. } if *actor == h_init && *scene == sid)),
        "teardown must emit DetachProp for attached medicine bottle"
    );
    assert!(
        stop_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::RestoreActorAppearance { actor, scene } if *actor == h_init && *scene == sid))
            && stop_cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::RestoreActorAppearance { actor, scene } if *actor == h_targ && *scene == sid)),
        "teardown must emit RestoreActorAppearance for both actors"
    );
    assert!(
        stop_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::SetPairwiseNoCollision { suppress: false, .. })),
        "teardown must restore pairwise collision"
    );
    assert!(
        stop_cmds
            .iter()
            .any(|c| matches!(c, SceneCommand::SetAmbientAiLock { actor, locked: false } if *actor == h_init))
            && stop_cmds
                .iter()
                .any(|c| matches!(c, SceneCommand::SetAmbientAiLock { actor, locked: false } if *actor == h_targ)),
        "teardown must unlock ambient AI for both actors"
    );
    bridge.execute_commands(tick, &stamp(tick, &stop_cmds));
    tick += 1;

    // Drain any graceful fade-out pose releases cleanly over 1.0s (60 ticks).
    for _ in 0..60 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick_with_clips(&world, &mut manager, &TestActorCtx, None, Some(&clips), &mut cmds);
        bridge.execute_commands(tick, &stamp(tick, &cmds));
        tick += 1;
    }

    assert_eq!(
        runner.active_fading_release_count(),
        0,
        "all graceful fade-out releases must complete cleanly"
    );
    assert_eq!(bridge.active_prop_count(), 0, "zero leaked attached props");
    assert_eq!(
        bridge.unclosed_appearance_snapshots(),
        0,
        "zero unclosed appearance snapshots"
    );
    assert_eq!(bridge.ai_locked_count(), 0, "zero leftover AI locks");
    assert_eq!(
        bridge.active_collision_suppressions(),
        0,
        "zero leftover pairwise collision suppressions"
    );
    assert_eq!(
        manager.ledger.active_dict_count(),
        0,
        "zero RAGE anim-dict streaming leaks"
    );
}

// =================================================================================================
// 12. Multi-corridor simultaneous mouth + pelvis anchors on a single node
// =================================================================================================
#[test]
fn multi_corridor_simultaneous_mouth_and_pelvis_on_single_node() {
    let manifest_toml = r#"
schema_version = 1

[pack]
id = "test.multi-corridor"
name = "Simultaneous Multi-Corridor Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.r_hand_probe]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.015
compliance = 0.0

[sockets.l_hand_probe]
parent_bone = "SKEL_L_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.018
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.025
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0

[sockets.pelvis_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.032
min_depth_m = 0.0
max_depth_m = 0.16
compliance = 0.0

[[scenes]]
id = "dual_corridor_scene"
display_name = "Dual Corridor Scene"
entry_node = "dual_loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "dual_loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "r_hand_probe"
  target_bone = "mouth_entry"
  max_cone_deg = 45.0

  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "l_hand_probe"
  target_bone = "pelvis_entry"
  max_cone_deg = 45.0

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@dual"
  anim_clip = "init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@dual"
  anim_clip = "targ"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
    let manifest = parse_manifest_toml(manifest_toml).expect("multi-corridor manifest parses");
    let lint_issues = lint_manifest(&manifest);
    assert!(
        lint_issues.iter().all(|i| i.severity != LintSeverity::Error),
        "multi-corridor manifest must lint cleanly, got {lint_issues:?}"
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);
    let skel = SkeletonMetrics::preset_average();

    let init_root = TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::IDENTITY);
    let targ_root = TransformPod::IDENTITY;
    let h_init = bridge.spawn_actor(1, init_root, skel, false);
    let h_targ = bridge.spawn_actor(2, targ_root, skel, false);

    let targ_bones = default_biped_bones(targ_root, skel);
    let head_p = bone_tf(&targ_bones, SKEL_HEAD).position_vec3();
    let pelv_p = bone_tf(&targ_bones, SKEL_PELVIS).position_vec3();
    let set_hands = |bridge: &mut MockBridge| {
        let mut init_bones = default_biped_bones(init_root, skel);
        for (bid, tf) in &mut init_bones {
            if *bid == SKEL_R_HAND {
                *tf = TransformPod::from_glam(head_p + Vec3::new(0.0, 0.04, 0.0), Quat::IDENTITY);
            } else if *bid == SKEL_L_HAND {
                *tf = TransformPod::from_glam(pelv_p + Vec3::new(0.0, 0.07, 0.0), Quat::IDENTITY);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
    };
    set_hands(&mut bridge);
    bridge.set_actor_bones(h_targ, targ_bones);

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.multi-corridor:dual_corridor_scene"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start dual corridor scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
    let mut cmds = Vec::new();
    for tick in 1..=8 {
        set_hands(&mut bridge);
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    let mouth_tel = runner
        .corridor_telemetry(sid, "mouth_entry")
        .expect("mouth_entry telemetry present");
    let pelvis_tel = runner
        .corridor_telemetry(sid, "pelvis_entry")
        .expect("pelvis_entry telemetry present");
    assert!(
        mouth_tel.entry_contact && (mouth_tel.depth_m - 0.04).abs() < 0.01,
        "unexpected mouth_tel: {mouth_tel:?}"
    );
    assert!(
        pelvis_tel.entry_contact && (pelvis_tel.depth_m - 0.07).abs() < 0.01,
        "unexpected pelvis_tel: {pelvis_tel:?}"
    );

    let has_r_eff = cmds.iter().any(|c| {
        matches!(c, SceneCommand::SetSixDofEffector { actor, source_bone_id, position_weight, .. }
            if *actor == h_init && *source_bone_id == SKEL_R_HAND && *position_weight > 0.5)
    });
    let has_l_eff = cmds.iter().any(|c| {
        matches!(c, SceneCommand::SetSixDofEffector { actor, source_bone_id, position_weight, .. }
            if *actor == h_init && *source_bone_id == SKEL_L_HAND && *position_weight > 0.5)
    });
    assert!(has_r_eff && has_l_eff, "both simultaneous corridor effectors must emit");

    let mut stop_cmds = Vec::new();
    assert!(runner.stop_scene_graceful(&mut manager, sid, Some(&world), &mut stop_cmds));
    assert_eq!(runner.active_count(), 0);
}

// =================================================================================================
// 13. Live candidate_target_bones arbitration in SceneRunner switches cleanly & zeros stale layers
// =================================================================================================
#[test]
fn live_candidate_target_arbitration_in_scenerunner_switches_and_zeros_stale_layers() {
    let manifest_toml = r#"
schema_version = 1

[pack]
id = "test.live-arbiter"
name = "Live Multi-Candidate Corridor Arbiter Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.probe_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.08, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.015
compliance = 0.0

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.030
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0
approach_angle_deg = 100.0
hold_aim_angle_deg = 42.0

[sockets.chest_entry]
parent_bone = "SKEL_Spine3"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "chest"
kind = "corridor"
entry_radius_m = 0.035
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.0
approach_angle_deg = 100.0
hold_aim_angle_deg = 42.0

[[scenes]]
id = "arbiter_scene"
display_name = "Arbiter Scene"
entry_node = "arbiter_loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "arbiter_loop"
duration_sec = 4.0
looping = true

  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_tip"
  candidate_target_bones = ["mouth_entry", "chest_entry"]
  max_cone_deg = 32.0

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@arb"
  anim_clip = "init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@arb"
  anim_clip = "targ"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
    let manifest = parse_manifest_toml(manifest_toml).expect("arbiter manifest parses");
    assert!(
        lint_manifest(&manifest)
            .iter()
            .all(|i| i.severity != LintSeverity::Error),
        "candidate_target_bones without target_bone must lint cleanly"
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);
    let skel = SkeletonMetrics::preset_average();

    let targ_root = TransformPod::IDENTITY;
    let init_root = TransformPod::from_glam(Vec3::new(0.0, -0.45, 0.0), Quat::IDENTITY);
    let h_init = bridge.spawn_actor(1, init_root, skel, false);
    let h_targ = bridge.spawn_actor(2, targ_root, skel, false);

    let targ_bones = default_biped_bones(targ_root, skel);
    let head_p = bone_tf(&targ_bones, SKEL_HEAD).position_vec3();
    let chest_p = bone_tf(&targ_bones, SKEL_SPINE3).position_vec3();
    bridge.set_actor_bones(h_targ, targ_bones);

    let set_probe = |bridge: &mut MockBridge, hand_pos: Vec3, hand_rot: Quat| {
        let mut init_bones = default_biped_bones(init_root, skel);
        for (bid, tf) in &mut init_bones {
            if *bid == SKEL_R_HAND {
                *tf = TransformPod::from_glam(hand_pos, hand_rot);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
    };

    // Phase 1: Probe tilted 14 deg directly in front of mouth_entry -> locks onto mouth_entry + head aim!
    let tilt_14 = Quat::from_rotation_x(14.0_f32.to_radians());
    set_probe(&mut bridge, head_p + Vec3::new(0.0, -0.05, 0.0), tilt_14);

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.live-arbiter:arbiter_scene"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start arbiter scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
    let mut cmds = Vec::new();
    for tick in 1..=8 {
        set_probe(&mut bridge, head_p + Vec3::new(0.0, -0.05, 0.0), tilt_14);
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }
    assert_eq!(
        runner.corridor_selected_target(sid, 0).as_deref(),
        Some("mouth_entry"),
        "probe aligned at mouth_entry must select mouth_entry"
    );
    let head_aim_clip = hash_canonical_str("__backlot_corridor_head_aim:clip");
    let torso_aim_clip = hash_canonical_str("__backlot_corridor_torso_aim:clip");
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, .. }
                if *actor == h_targ && *clip_hash == head_aim_clip && *weight > 0.5
        )),
        "mouth_entry lock must emit cooperative head aim"
    );

    // Phase 2: Move probe deliberately to chest_entry -> switches cleanly to chest_entry,
    // emits torso cooperative aim, AND zeroes stale head aim layer!
    set_probe(&mut bridge, chest_p + Vec3::new(0.0, -0.05, 0.0), tilt_14);
    bridge.capture_snapshot(9, &mut world);
    world.delta_sec = 1.0 / 60.0;
    cmds.clear();
    runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
    bridge.execute_commands(9, &stamp(9, &cmds));
    assert_eq!(
        runner.corridor_selected_target(sid, 0).as_deref(),
        Some("chest_entry"),
        "probe moved to chest_entry must switch to chest_entry"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, .. }
                if *actor == h_targ && *clip_hash == torso_aim_clip && *weight > 0.5
        )),
        "chest_entry lock must emit cooperative torso aim"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, .. }
                if *actor == h_targ && *clip_hash == head_aim_clip && *weight == 0.0
        )),
        "switching away from mouth_entry must cleanly zero stale head aim layer"
    );

    // Phase 3: Move probe behind target's back (rear hemisphere +Y = +0.25) -> rejects all & zeroes effector + torso aim!
    set_probe(&mut bridge, chest_p + Vec3::new(0.0, 0.25, 0.0), Quat::IDENTITY);
    bridge.capture_snapshot(10, &mut world);
    world.delta_sec = 1.0 / 60.0;
    cmds.clear();
    runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
    assert_eq!(
        runner.corridor_selected_target(sid, 0),
        None,
        "rear-hemisphere probe must reject all candidates"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, weight, .. }
                if *actor == h_targ && *clip_hash == torso_aim_clip && *weight == 0.0
        )),
        "disengagement must cleanly zero stale torso aim layer"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SetSixDofEffector { actor, source_bone_id, position_weight, .. }
                if *actor == h_init && *source_bone_id == SKEL_R_HAND && *position_weight == 0.0
        )),
        "disengagement must zero the corridor 6-DoF effector"
    );
}

// =================================================================================================
// 14. Region-scoped recoil isolation & cooperative pelvis/torso counter-aim
// =================================================================================================
#[test]
fn region_scoped_recoil_isolation_and_cooperative_pelvis_torso_counter_aim() {
    assert_eq!(
        classify_corridor_body_region(Some("head"), "SKEL_Head"),
        CorridorBodyRegion::HeadFace
    );
    assert_eq!(
        classify_corridor_body_region(None, "FB_Jaw"),
        CorridorBodyRegion::HeadFace
    );
    assert_eq!(
        classify_corridor_body_region(Some("pelvis"), "SKEL_Pelvis"),
        CorridorBodyRegion::PelvisLower
    );
    assert_eq!(
        classify_corridor_body_region(Some("chest"), "SKEL_Spine3"),
        CorridorBodyRegion::TorsoChest
    );
    assert_eq!(
        classify_corridor_body_region(None, "SKEL_R_Hand"),
        CorridorBodyRegion::Limb
    );

    let run_pelvis_case = |allow_pelvis_comp: bool| -> (bool, f32, f32, f32) {
        let manifest_toml = format!(
            r#"
schema_version = 1

[pack]
id = "test.pelvis-region"
name = "Pelvis Region Isolation & Counter-Aim Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.probe_tip]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.020
compliance = 0.0

[sockets.pelvis_corridor]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.035
min_depth_m = 0.0
max_depth_m = 0.16
compliance = 0.0

[[body_profiles]]
[body_profiles.body]
id = "custom_pelvis_body"
name = "Custom Pelvis Body"
version = "1.0.0"
[body_profiles.match]
ped_model_hashes = [7777]
[body_profiles.aux_bones]
"@role:aux.glute_l" = ["CUSTOM_L_GLUTE"]
"@role:aux.glute_r" = ["CUSTOM_R_GLUTE"]
"@role:aux.belly" = ["CUSTOM_BELLY"]

[[spring_bones]]
id = "cheek_l_guard"
bone = "@role:face.cheek_l"
freq_hz = 5.0
damping = 0.35
response = 0.45
max_offset_mm = 15.0
max_rot_deg = 8.0

[[spring_bones]]
id = "glute_l_soft"
bone = "@role:aux.glute_l"
freq_hz = 4.2
damping = 0.25
response = 0.45
max_offset_mm = 25.0
max_rot_deg = 15.0
soft_clamp = true
squash_strength = 0.20

[[spring_bones]]
id = "glute_r_soft"
bone = "@role:aux.glute_r"
freq_hz = 4.2
damping = 0.25
response = 0.45
max_offset_mm = 25.0
max_rot_deg = 15.0
soft_clamp = true
squash_strength = 0.20

[[scenes]]
id = "pelvis_region_scene"
display_name = "Pelvis Region Scene"
entry_node = "pelvis_loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true
allow_pelvis_compensation = {allow_pelvis_comp}

[[scenes.nodes]]
id = "pelvis_loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_tip"
  target_bone = "pelvis_corridor"
  max_cone_deg = 35.0

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@pelv"
  anim_clip = "init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@pelv"
  anim_clip = "targ"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#
        );
        let manifest = parse_manifest_toml(&manifest_toml).expect("pelvis manifest parses");
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();

        let targ_root = TransformPod::IDENTITY;
        let init_root = TransformPod::from_glam(Vec3::new(0.0, -0.55, 0.0), Quat::IDENTITY);
        let h_init = bridge.spawn_actor(1, init_root, skel, false);
        let h_targ = bridge.spawn_actor(7777, targ_root, skel, false);

        let targ_bones = default_biped_bones(targ_root, skel);
        let pelv_p = bone_tf(&targ_bones, SKEL_PELVIS).position_vec3();
        bridge.set_actor_bones(h_targ, targ_bones.clone());

        let set_probe_depth = |bridge: &mut MockBridge, depth_y: f32| {
            let mut init_bones = default_biped_bones(init_root, skel);
            let rot = Quat::from_rotation_x(24.0_f32.to_radians());
            let tip_world = pelv_p + Vec3::new(0.0, depth_y, 0.0);
            let hand_world = tip_world - rot * Vec3::new(0.0, 0.12, 0.0);
            for (bid, tf) in &mut init_bones {
                if *bid == SKEL_R_HAND {
                    *tf = TransformPod::from_glam(hand_world, rot);
                }
            }
            bridge.set_actor_bones(h_init, init_bones);
        };
        set_probe_depth(&mut bridge, 0.01);

        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.pelvis-region:pelvis_region_scene"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start pelvis scene");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let pelvis_aim_clip = hash_canonical_str("__backlot_corridor_pelvis_aim:clip");
        let spring_clip = hash_canonical_str("__backlot_spring_bones:clip");
        let cheek_l_id = resolve_bone_id("@role:face.cheek_l");
        let glute_l_id = resolve_bone_id("CUSTOM_L_GLUTE");
        let glute_r_id = resolve_bone_id("CUSTOM_R_GLUTE");

        let mut saw_pelvis_aim = false;
        let mut max_pelvis_aim_deg = 0.0_f32;
        let mut max_glute_mm = 0.0_f32;
        let mut max_cheek_mm = 0.0_f32;

        let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
        let mut cmds = Vec::new();
        for step in 0..40 {
            let t = step as f32 / 60.0;
            let depth = 0.02 + 0.12 * (TAU * 1.6 * t).sin().max(0.0);
            set_probe_depth(&mut bridge, depth);
            // Keep target skeleton world pose stationary so any displacement on `cheek_l_guard`
            // vs `glute_l/r_soft` reflects strictly direct corridor recoil/impact impulses rather
            // than passive inertial lag from pelvis rotation or procedural chest breathing.
            bridge.set_actor_bones(h_targ, targ_bones.clone());
            let tick = 1 + step as u64;
            bridge.capture_snapshot(tick, &mut world);
            for a in &mut world.actors {
                if a.handle == h_targ {
                    a.anatomy_key.ped_model_hash = 7777;
                }
            }
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
            bridge.execute_commands(tick, &stamp(tick, &cmds));
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    weight,
                    overrides,
                    ..
                } = cmd
                {
                    if *actor == h_targ && *clip_hash == pelvis_aim_clip && *weight > 0.5 {
                        saw_pelvis_aim = true;
                        let total_deg: f32 = overrides
                            .iter()
                            .filter(|o| o.bone_id == SKEL_PELVIS || o.bone_id == SKEL_SPINE0)
                            .filter_map(|o| o.local_rotation)
                            .map(quat_angle_deg)
                            .sum();
                        max_pelvis_aim_deg = max_pelvis_aim_deg.max(total_deg);
                    }
                    if *actor == h_targ && *clip_hash == spring_clip {
                        for ov in overrides {
                            let disp_mm = ov
                                .local_translation
                                .map(|t| Vec3::from_array(t).length() * 1000.0)
                                .unwrap_or(0.0);
                            if ov.bone_id == glute_l_id || ov.bone_id == glute_r_id {
                                max_glute_mm = max_glute_mm.max(disp_mm);
                            } else if ov.bone_id == cheek_l_id {
                                max_cheek_mm = max_cheek_mm.max(disp_mm);
                            }
                        }
                    }
                }
            }
        }
        (saw_pelvis_aim, max_pelvis_aim_deg, max_glute_mm, max_cheek_mm)
    };

    let (aim_on, aim_deg, glute_mm, cheek_mm) = run_pelvis_case(true);
    assert!(
        aim_on && aim_deg > 1.0 && aim_deg <= 12.1,
        "cooperative pelvis counter-aim must activate within <=12 deg when allowed: on={aim_on}, deg={aim_deg:.2}"
    );
    assert!(
        glute_mm > 1.0,
        "PelvisLower corridor must excite target glute aux springs, got {glute_mm:.3}mm"
    );
    assert!(
        cheek_mm < 1e-3,
        "PelvisLower corridor must NEVER contaminate target facial cheek springs, got {cheek_mm:.4}mm"
    );

    let (aim_off, _, _, _) = run_pelvis_case(false);
    assert!(
        !aim_off,
        "cooperative pelvis counter-aim must respect allow_pelvis_compensation = false"
    );
}

// =================================================================================================
// 15. SceneRunner Tier 2 DeformFieldPod emission (mouth + pelvis) & Tier 1 BodySwapPlanner lifecycle
// =================================================================================================
#[test]
fn runner_emits_live_deform_fields_for_mouth_and_pelvis_and_integrates_body_swap_planner() {
    let manifest_toml = r#"
schema_version = 1

[pack]
id = "test.tier2-deform-and-swap"
name = "Tier 2 Deform Field & Body Swap Integration"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.probe_mouth]
parent_bone = "SKEL_L_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.025
stroke_drag = 0.60
stroke_follow_through = 0.45
compliance = 0.0

[sockets.probe_pelvis]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.12, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.025
stroke_drag = 0.60
stroke_follow_through = 0.45
compliance = 0.0

[sockets.oral_corridor]
parent_bone = "SKEL_Head"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.018
min_depth_m = 0.0
max_depth_m = 0.14
compliance = 0.0

[sockets.pelvis_corridor]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.018
min_depth_m = 0.0
max_depth_m = 0.16
compliance = 0.0

[[scenes]]
id = "dual_corridor_deform"
display_name = "Dual Corridor Deform"
entry_node = "engage"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "engage"
duration_sec = 2.0
looping = true

  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_mouth"
  target_bone = "oral_corridor"
  max_cone_deg = 35.0

  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_pelvis"
  target_bone = "pelvis_corridor"
  max_cone_deg = 35.0

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@deform"
  anim_clip = "init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@deform"
  anim_clip = "targ"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;

    let manifest = parse_manifest_toml(manifest_toml).expect("dual deform manifest parses");
    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);
    let skel = SkeletonMetrics::preset_average();

    let targ_root = TransformPod::IDENTITY;
    let init_root = TransformPod::from_glam(Vec3::new(0.0, -0.50, 0.0), Quat::IDENTITY);
    let h_init = bridge.spawn_actor(101, init_root, skel, false);
    let h_targ = bridge.spawn_actor(202, targ_root, skel, false);

    let targ_bones = default_biped_bones(targ_root, skel);
    let head_p = bone_tf(&targ_bones, SKEL_HEAD).position_vec3();
    let pelv_p = bone_tf(&targ_bones, SKEL_PELVIS).position_vec3();
    bridge.set_actor_bones(h_targ, targ_bones.clone());

    let set_probes = |bridge: &mut MockBridge, mouth_depth: f32, pelvis_depth: f32| {
        let mut init_bones = default_biped_bones(init_root, skel);
        for (bid, tf) in &mut init_bones {
            if *bid == SKEL_L_HAND {
                let tip = head_p + Vec3::new(0.0, mouth_depth, 0.0);
                *tf = TransformPod::from_glam(tip - Vec3::new(0.0, 0.12, 0.0), Quat::IDENTITY);
            } else if *bid == SKEL_R_HAND {
                let tip = pelv_p + Vec3::new(0.0, pelvis_depth, 0.0);
                *tf = TransformPod::from_glam(tip - Vec3::new(0.0, 0.12, 0.0), Quat::IDENTITY);
            }
        }
        bridge.set_actor_bones(h_init, init_bones);
    };
    set_probes(&mut bridge, 0.02, 0.02);

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.tier2-deform-and-swap:dual_corridor_deform"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start dual corridor deform scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
    let mut cmds = Vec::new();
    let mut saw_oral_radial = false;
    let mut saw_oral_bulge = false;
    let mut saw_oral_drag = false;
    let mut saw_pelv_radial = false;
    let mut saw_pelv_bulge = false;
    let mut saw_pelv_drag = false;
    let mut peak_primitives = Vec::new();

    for step in 0..24u64 {
        let t = step as f32 / 60.0;
        let mouth_d = 0.03 + 0.08 * (TAU * 1.4 * t).sin().max(0.0);
        let pelv_d = 0.03 + 0.10 * (TAU * 1.4 * t).sin().max(0.0);
        set_probes(&mut bridge, mouth_d, pelv_d);
        bridge.set_actor_bones(h_targ, targ_bones.clone());
        let tick = 1 + step;
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        bridge.execute_commands(tick, &stamp(tick, &cmds));

        let buf = runner.active_deform_buffer();
        assert_eq!(buf.tick, tick);
        let prims = buf.primitives_for_actor(h_targ);
        for p in &prims {
            assert_eq!(
                p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY,
                0,
                "vanilla target must receive full-strength Tier 2 deformation"
            );
            let is_head = (p.region_mask & DEFORM_REGION_HEAD_FACE) != 0;
            let is_pelv = (p.region_mask & DEFORM_REGION_PELVIS_LOWER) != 0;
            match p.primitive_kind() {
                DeformPrimitiveKind::RadialStretch if is_head => saw_oral_radial = true,
                DeformPrimitiveKind::CorridorBulge if is_head => saw_oral_bulge = true,
                DeformPrimitiveKind::SurfaceDrag if is_head => saw_oral_drag = true,
                DeformPrimitiveKind::RadialStretch if is_pelv => saw_pelv_radial = true,
                DeformPrimitiveKind::CorridorBulge if is_pelv => saw_pelv_bulge = true,
                DeformPrimitiveKind::SurfaceDrag if is_pelv => saw_pelv_drag = true,
                _ => {}
            }
        }
        if prims.len() >= peak_primitives.len() && step >= 6 {
            peak_primitives = prims;
        }
    }

    assert!(
        saw_oral_radial && saw_oral_bulge && saw_oral_drag,
        "mouth corridor must emit RadialStretch/CorridorBulge/SurfaceDrag: radial={saw_oral_radial}, bulge={saw_oral_bulge}, drag={saw_oral_drag}"
    );
    assert!(
        saw_pelv_radial && saw_pelv_bulge && saw_pelv_drag,
        "pelvic corridor must emit RadialStretch/CorridorBulge/SurfaceDrag: radial={saw_pelv_radial}, bulge={saw_pelv_bulge}, drag={saw_pelv_drag}"
    );

    // Verify CPU vertex evaluator visibly deforms vanilla orifice & deep bulge vertices
    // without NaN and with strict region-mask isolation (zero cross-region bleed).
    let oral_rim = head_p + Vec3::new(0.022, 0.0, 0.0);
    let (oral_out_pos, oral_out_nrm) =
        evaluate_deform_vertex_cpu(oral_rim, Vec3::X, &peak_primitives);
    assert!(oral_out_pos.is_finite() && oral_out_nrm.is_finite());
    assert!(
        (oral_out_pos - oral_rim).x > 0.001,
        "vanilla oral rim vertex must dilate outward along +X, delta={:?}",
        oral_out_pos - oral_rim
    );
    let (oral_cross_pos, _) = evaluate_deform_vertex_cpu_filtered(
        oral_rim,
        Vec3::X,
        &peak_primitives,
        None,
        DEFORM_REGION_PELVIS_LOWER,
    );
    assert!(
        (oral_cross_pos - oral_rim).length() < 1e-6,
        "pelvic region primitives must never bleed onto oral rim vertex"
    );

    let pelv_rim = pelv_p + Vec3::new(0.022, 0.0, 0.0);
    let (pelv_out_pos, pelv_out_nrm) =
        evaluate_deform_vertex_cpu(pelv_rim, Vec3::X, &peak_primitives);
    assert!(pelv_out_pos.is_finite() && pelv_out_nrm.is_finite());
    assert!(
        (pelv_out_pos - pelv_rim).x > 0.001,
        "vanilla pelvic rim vertex must dilate outward along +X, delta={:?}",
        pelv_out_pos - pelv_rim
    );
    let (pelv_cross_pos, _) = evaluate_deform_vertex_cpu_filtered(
        pelv_rim,
        Vec3::X,
        &peak_primitives,
        None,
        DEFORM_REGION_HEAD_FACE,
    );
    assert!(
        (pelv_cross_pos - pelv_rim).length() < 1e-6,
        "head/face primitives must never bleed onto pelvic rim vertex"
    );

    // BodySwapPlanner: shared base-body Tier 1 swap vs unique-story-ped Tier 2 fallback,
    // Tier 1 micro-surface attenuation while swapped, and automatic restore on scene exit.
    let shared_profile = parse_body_profile_toml(
        r#"
schema_version = 1
[body]
id = "backlot.shared-base-t1"
name = "Shared Base T1"
version = "1.0.0"
[match]
skeleton_sig_hashes = [5001]
[body_swap]
template_id = "shared_t1_female"
trigger = "on_slot_exposed"
allow_unique_story_peds = false
tier2_fallback_on_unmatched = true
[body_swap.slots.upper_torso]
component_id = 3
drawable_id = 15
[body_swap.slots.lower_body]
component_id = 4
drawable_id = 15
"#,
    )
    .expect("shared body_swap profile parses");

    let modular_key = AnatomyIdentityKey {
        ped_model_hash: 0xAA00_0001,
        base_body_upper_hash: 0,
        base_body_lower_hash: 0,
        skeleton_sig_hash: 5001,
        weight_bucket_q: 0,
    };
    let mut garments = BTreeMap::new();
    garments.insert(GarmentSlot::Top, GarmentState::Worn);
    garments.insert(GarmentSlot::Bottom, GarmentState::Removed);

    let modular_decision = runner.body_swap_planner().plan_for_actor(
        h_targ,
        modular_key,
        false,
        &garments,
        false,
        std::slice::from_ref(&shared_profile),
    );
    match &modular_decision {
        BodySwapDecision::ApplyTier1ComponentSwap {
            swaps,
            preservation,
            ..
        } => {
            assert!(preservation.preserves_core_identity());
            assert_eq!(swaps.len(), 1, "only exposed LowerBody slot must swap");
            assert_eq!(swaps[0].0, BodySwapSlot::LowerBody);
        }
        other => panic!("expected ApplyTier1ComponentSwap for modular NPC, got {other:?}"),
    }

    let story_decision = runner.body_swap_planner().plan_for_actor(
        EntityHandle::new(999, 1),
        modular_key,
        true,
        &garments,
        false,
        std::slice::from_ref(&shared_profile),
    );
    assert_eq!(
        story_decision,
        BodySwapDecision::FallbackTier2GpuDeform {
            reason: BodySwapFallbackReason::UniqueStoryPedPreserved
        }
    );

    let mut originals = BTreeMap::new();
    originals.insert(
        BodySwapSlot::LowerBody,
        OriginalSlotSnapshot {
            component_id: 4,
            drawable_id: 7,
            texture_id: 2,
            palette_id: 0,
        },
    );
    assert!(runner
        .body_swap_planner_mut()
        .apply_swap_record(h_targ, &modular_decision, originals)
        .is_some());
    assert!(runner.body_swap_planner().is_swapped(h_targ));

    // Next tick: active LowerBody Tier 1 swap attenuates PelvisLower to micro-surface while
    // HeadFace remains full-strength vanilla Tier 2!
    set_probes(&mut bridge, 0.08, 0.09);
    bridge.set_actor_bones(h_targ, targ_bones);
    bridge.capture_snapshot(100, &mut world);
    world.delta_sec = 1.0 / 60.0;
    cmds.clear();
    runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
    let swapped_prims = runner.active_deform_buffer().primitives_for_actor(h_targ);
    assert!(
        swapped_prims.iter().any(|p| (p.region_mask & DEFORM_REGION_PELVIS_LOWER) != 0
            && (p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY) != 0),
        "active LowerBody Tier 1 swap must mark PelvisLower deform fields as micro-surface"
    );
    assert!(
        swapped_prims.iter().any(|p| (p.region_mask & DEFORM_REGION_HEAD_FACE) != 0
            && (p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY) == 0),
        "uncovered HeadFace must remain full-strength Tier 2 while only LowerBody is swapped"
    );

    // Aborting the scene restores the swapped actor cleanly and emits SwapVariation restore command.
    cmds.clear();
    assert!(runner.abort_scene(&mut manager, sid, &mut cmds));
    assert!(
        !runner.body_swap_planner().is_swapped(h_targ),
        "scene teardown must clear active body swap record"
    );
    assert!(
        cmds.iter().any(|c| matches!(
            c,
            SceneCommand::SwapVariation { actor, slot: 4, drawable: 7, texture: 2 }
                if *actor == h_targ
        )),
        "scene teardown must emit exact pre-scene SwapVariation restoration command"
    );
}

// =================================================================================================
// 16. Tapered Bottle Oral Entry-Rim Dilation & Hard Axial Shoulder-Stop Clamping
// =================================================================================================
#[test]
fn tapered_bottle_oral_corridor_tracks_entry_rim_and_engages_shoulder_stop_before_barrel_clips() {
    use backlot_stage::corridor::{
        compute_tapered_shoulder_stop_depth, solve_corridor_contact_tapered, TaperedProbeSpec,
    };

    let radii_tip_to_base = [0.010_f32, 0.014, 0.034, 0.034];
    let bottle_len_m = 0.218_f32;
    let entry_radius_m = 0.020_f32;
    let max_safe_dilation_m = 0.026_f32;

    let expected_stop_depth = compute_tapered_shoulder_stop_depth(
        &radii_tip_to_base,
        bottle_len_m,
        max_safe_dilation_m,
    )
    .expect("bottle shoulder must cross 26 mm safe oral dilation");
    // Stations on 0.218 m: [0.0, 0.07267, 0.14533, 0.218]; 0.014 -> 0.034 crosses 0.026 at 60%.
    assert!(
        (expected_stop_depth - 0.116267).abs() < 1e-4,
        "unexpected shoulder-stop depth {expected_stop_depth:.6}"
    );

    let taper = TaperedProbeSpec {
        segment_radii_tip_to_base_m: &radii_tip_to_base,
        probe_length_m: bottle_len_m,
        max_safe_dilation_m: Some(max_safe_dilation_m),
    };

    let corridor = CorridorGeometry {
        entry_radius_m,
        min_depth_m: 0.0,
        max_depth_m: 0.160,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };
    let opts = CorridorExtendedOptions {
        biomechanics: Some(CorridorBiomechanics {
            firmness: 0.45,
            friction: 0.30,
            responsiveness: 0.75,
        }),
        parent_scale: 1.0,
        ..Default::default()
    };

    let mut hyst = CorridorHysteresisState::default();
    let mut tip_y = -0.04_f32;
    let mut prev_depth: Option<f32> = None;
    let mut rim_at_entry = None;
    let mut rim_at_neck = None;
    let mut max_observed_rim = 0.0_f32;
    let mut max_clamped_depth = 0.0_f32;
    let mut saw_shoulder_stop = false;

    // Simulate 60 Hz inward insertion driving past the shoulder into the 34 mm barrel (`0.15 m`).
    for step in 0..80 {
        let commanded_y = (-0.04 + step as f32 * 0.0025).min(0.155);
        // Apply previous frame's shoulder-stop/axial correction as IK feedback would, while
        // trying to advance inward each frame.
        tip_y = (tip_y + 0.0025).min(commanded_y);

        let input = CorridorSolveInput {
            corridor_world: TransformPod::IDENTITY,
            corridor: corridor.clone(),
            probe_base_world: TransformPod::from_glam(
                Vec3::new(0.0, tip_y - bottle_len_m, 0.0),
                Quat::IDENTITY,
            ),
            probe_tip_world: Vec3::new(0.0, tip_y, 0.0),
            probe_radius_m: 0.034,
            chain: None,
            prev_depth_m: prev_depth,
            dt: 1.0 / 60.0,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let out = solve_corridor_contact_tapered(&input, &opts, Some(&taper), None, Some(&mut hyst));
        assert_telemetry_finite(&out.base.base.telemetry, "tapered_bottle_step");

        let d = out.base.base.telemetry.depth_m;
        if (d - 0.002).abs() < 0.003 && rim_at_entry.is_none() {
            rim_at_entry = Some(out.rim_radius_at_entry_m);
        }
        if (d - bottle_len_m / 3.0).abs() < 0.003 {
            rim_at_neck = Some(out.rim_radius_at_entry_m);
        }
        max_observed_rim = max_observed_rim.max(out.rim_radius_at_entry_m);
        max_clamped_depth = max_clamped_depth.max(out.base.base.clamped_depth_m);
        if out.shoulder_stop_engaged {
            saw_shoulder_stop = true;
            assert!(
                out.base.base.clamped_depth_m <= expected_stop_depth + 1e-5,
                "shoulder stop must clamp depth <= {expected_stop_depth:.4}, got {:.4}",
                out.base.base.clamped_depth_m
            );
        }

        // Apply solver position correction (hard shoulder-stop prevents advancing into 34 mm barrel).
        tip_y += out.base.base.probe_position_correction_world.y;
        prev_depth = Some(d);
    }

    let r_entry = rim_at_entry.expect("must sample tip entry rim near d=0");
    let r_neck = rim_at_neck.expect("must sample neck rim near d=len/3");
    assert!(
        (0.0099..=0.0115).contains(&r_entry),
        "tip entry rim must start near 0.010 m, got {r_entry:.5}"
    );
    assert!(
        (r_neck - 0.014).abs() < 0.001,
        "neck rim must track ~0.014 m, got {r_neck:.5}"
    );
    assert!(
        (max_observed_rim - max_safe_dilation_m).abs() < 0.0015,
        "rim radius must peak near max_safe_dilation=0.026 m without admitting 34 mm barrel, got {max_observed_rim:.5}"
    );
    assert!(saw_shoulder_stop, "hard axial shoulder-stop must engage before 34 mm barrel");
    assert!(
        max_clamped_depth <= expected_stop_depth + 1e-4,
        "bottle tip depth {max_clamped_depth:.5} exceeded shoulder stop {expected_stop_depth:.5}"
    );
    assert!(
        tip_y <= expected_stop_depth + 0.002,
        "closed-loop bottle tip y={tip_y:.5} clipped past shoulder stop {expected_stop_depth:.5}"
    );

    // Also verify authored max_depth = 0.080 m stops cleanly when shoulder-stop sits within 0.080 m
    // (e.g., 0.120 m tapered neck/shoulder section where 34 mm barrel begins at 0.080 m).
    let neck_section_taper = TaperedProbeSpec {
        segment_radii_tip_to_base_m: &[0.010, 0.014, 0.034, 0.034],
        probe_length_m: 0.120,
        max_safe_dilation_m: Some(0.026),
    };
    let short_corridor = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.080,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    };
    let stop_short = compute_tapered_shoulder_stop_depth(
        neck_section_taper.segment_radii_tip_to_base_m,
        neck_section_taper.probe_length_m,
        0.026,
    )
    .unwrap();
    assert!((stop_short - 0.064).abs() < 1e-5);
    let overshoot_input = CorridorSolveInput {
        corridor_world: TransformPod::IDENTITY,
        corridor: short_corridor,
        probe_base_world: TransformPod::from_glam(Vec3::new(0.0, -0.04, 0.0), Quat::IDENTITY),
        probe_tip_world: Vec3::new(0.0, 0.080, 0.0),
        probe_radius_m: 0.034,
        chain: None,
        prev_depth_m: Some(0.060),
        dt: 1.0 / 60.0,
        probe_yield: 1.0,
        corridor_yield: 0.0,
    };
    let clamped_out = solve_corridor_contact_tapered(
        &overshoot_input,
        &CorridorExtendedOptions::default(),
        Some(&neck_section_taper),
        None,
        None,
    );
    assert!(clamped_out.shoulder_stop_engaged);
    assert!((clamped_out.effective_max_depth_m - stop_short).abs() < 1e-5);
    assert!((clamped_out.base.base.clamped_depth_m - stop_short).abs() < 1e-5);
    assert!((clamped_out.rim_radius_at_entry_m - 0.026).abs() < 1e-5);
}

#[test]
fn tonic_care_zero_arm_snapping_across_heights_and_elevated_deck() {
    use backlot_bridge::bones::{SKEL_HEAD, SKEL_R_FOREARM, SKEL_R_UPPER_ARM};

    let pack_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
    let loaded = load_packs_from_dir(&pack_dir).expect("load tonic-care pack");
    let pack = &loaded.packs[0];
    let mut clips = BclipLibrary::new();
    clips
        .load_dir_for_pack(&pack.pack.id, &pack_dir, "clips")
        .expect("load clips");

    // Exact live RDR2 `export-rig-calibration` metrics captured from Arthur (66818) & Dutch (287259).
    let mut live_arthur = SkeletonMetrics::preset_average();
    live_arthur.pelvis_height_mm = 985;
    live_arthur.shoulder_height_mm = 1310;
    live_arthur.shoulder_width_mm = 370;
    live_arthur.arm_span_mm = 1565;
    live_arthur.chest_width_mm = 445;
    live_arthur.chest_anterior_mm = 55;
    live_arthur.chest_posterior_mm = 220;
    live_arthur.waist_width_mm = 375;
    live_arthur.arm_radius_mm = 45;

    let mut live_dutch = SkeletonMetrics::preset_average();
    live_dutch.pelvis_height_mm = 985;
    live_dutch.shoulder_height_mm = 1310;
    live_dutch.shoulder_width_mm = 370;
    live_dutch.arm_span_mm = 1565;
    live_dutch.chest_width_mm = 195;
    live_dutch.chest_anterior_mm = 40;
    live_dutch.chest_posterior_mm = 260;
    live_dutch.waist_width_mm = 420;
    live_dutch.arm_radius_mm = 45;

    let cases = [
        (
            "molly_5ft0_level",
            SkeletonMetrics::preset_average(),
            SkeletonMetrics::preset_5ft0(),
            0.0f32,
            0.0f32,
        ),
        (
            "dutch_avg_level",
            SkeletonMetrics::preset_average(),
            SkeletonMetrics::preset_average(),
            0.0f32,
            0.0f32,
        ),
        ("live_arthur_dutch_exact", live_arthur, live_dutch, 0.0f32, 0.0f32),
        (
            "live_arthur_dutch_elevated_5cm",
            live_arthur,
            live_dutch,
            0.05f32,
            0.0f32,
        ),
        (
            "live_arthur_dutch_rotated_137deg",
            live_arthur,
            live_dutch,
            0.0f32,
            137.0f32.to_radians(),
        ),
        (
            "petite_5ft0_initiator_tall_6ft5_target",
            SkeletonMetrics::preset_5ft0(),
            SkeletonMetrics::preset_6ft5(),
            0.0f32,
            0.0f32,
        ),
        (
            "tall_6ft5_initiator_petite_5ft0_target",
            SkeletonMetrics::preset_6ft5(),
            SkeletonMetrics::preset_5ft0(),
            0.0f32,
            0.0f32,
        ),
    ];

    let bottle_hash = hash_canonical_str("p_bottlemedicine01x");

    for (label, init_skel, targ_skel, target_dz, world_yaw) in cases {
        let mut bridge = MockBridge::new(1.0 / 60.0);
        for scene in &pack.scenes {
            for node in &scene.nodes {
                for clip_spec in &node.clips {
                    if let Some(rel) = clip_spec.bclip_path.as_deref() {
                        if let Some(bclip) = clips.get_for_pack(Some(&pack.pack.id), rel) {
                            if bclip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                                let clip_hash = joaat(&clip_spec.anim_clip) as u64;
                                bridge.register_tpose_clip(clip_hash);
                            }
                        }
                    }
                }
            }
        }
        // Spawn within capture radius facing each other under arbitrary world yaw.
        let q_world = Quat::from_rotation_z(world_yaw);
        let init_pos = q_world * Vec3::new(0.0, 0.645, 0.0);
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(init_pos, q_world),
            init_skel,
            true,
        );
        let h_targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(
                Vec3::new(0.0, 0.0, target_dz),
                (q_world * Quat::from_rotation_z(std::f32::consts::PI)).normalize(),
            ),
            targ_skel,
            false,
        );

        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&loaded.packs, &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let scene_hash = hash_canonical_str("backlot.poc.tonic-care:tonic_care_feed");
        let sid = runner
            .start_scene(&mut manager, scene_hash, roles, None, &mut init_cmds)
            .expect("start scene");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let mut cmds = Vec::new();
        let mut prev_elbow: Option<Vec3> = None;
        let mut prev_u_rot: Option<Quat> = None;
        let mut max_ik_elbow_step_mm = 0.0f32;
        let mut max_ik_elbow_step_frame = 0usize;
        let mut max_ik_u_rot_step_deg = 0.0f32;
        let mut max_ik_u_rot_step_frame = 0usize;
        let mut max_all_elbow_step_mm = 0.0f32;
        let mut max_all_u_rot_step_deg = 0.0f32;
        let mut worst_elbow_dz = f32::NEG_INFINITY;
        let mut worst_elbow_dz_frame = 0usize;
        let mut worst_hand_above_head = f32::NEG_INFINITY;
        let mut worst_hand_above_head_frame = 0usize;
        let mut ik_active_frames = 0usize;

        let mut playing_frames = 0usize;
        for tick in 1u64..=360 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            world.attached_props.clear();
            world
                .attached_props
                .push(AttachedPropSnapshot::from_half_extents(
                    h_init,
                    bottle_hash,
                    SKEL_R_HAND,
                    [0.034, 0.033, 0.109],
                ));
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &TestActorCtx, None, Some(&clips), &mut cmds);
            let ik_pos_w = cmds
                .iter()
                .rev()
                .find_map(|c| match c {
                    SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash,
                        weight,
                        overrides,
                        ..
                    } if *actor == h_init && *clip_hash == backlot_bridge::PRE_EXPR_IK_CLIP_HASH => {
                        overrides
                            .iter()
                            .find(|o| o.bone_id == SKEL_R_UPPER_ARM)
                            .map(|o| (o.weight * *weight).clamp(0.0, 1.0))
                    }
                    _ => None,
                })
                .unwrap_or(0.0);
            bridge.execute_commands(tick, &stamp(tick, &cmds));

            if runner.scene_phase(sid) == Some(&ScenePhase::Playing) {
                playing_frames += 1;
                bridge.capture_snapshot(tick, &mut world);
                let init_snap = world.actors.iter().find(|a| a.handle == h_init).unwrap();
                let targ_snap = world.actors.iter().find(|a| a.handle == h_targ).unwrap();
                let init_bones = world.bones_for(init_snap);
                let targ_bones = world.bones_for(targ_snap);
                let sh = init_bones.iter().find(|&&(id, _)| id == SKEL_R_UPPER_ARM).unwrap().1;
                let el = init_bones.iter().find(|&&(id, _)| id == SKEL_R_FOREARM).unwrap().1;
                let ha = init_bones.iter().find(|&&(id, _)| id == SKEL_R_HAND).unwrap().1;
                let hd = targ_bones.iter().find(|&&(id, _)| id == SKEL_HEAD).unwrap().1;

                let el_dz = el.position[2] - sh.position[2];
                if el_dz > worst_elbow_dz {
                    worst_elbow_dz = el_dz;
                    worst_elbow_dz_frame = playing_frames;
                }
                if ik_pos_w > 0.85 {
                    let ha_above_hd = ha.position[2] - hd.position[2];
                    if ha_above_hd > worst_hand_above_head {
                        worst_hand_above_head = ha_above_hd;
                        worst_hand_above_head_frame = playing_frames;
                    }
                }
                let el_v = el.position_vec3();
                let u_q = sh.rotation_quat();
                if ik_pos_w > 0.01 {
                    ik_active_frames += 1;
                }
                if let (Some(pe), Some(pu)) = (prev_elbow, prev_u_rot) {
                    if playing_frames > 5 {
                        let step_mm = el_v.distance(pe) * 1000.0;
                        let ang_deg = u_q.angle_between(pu).to_degrees();
                        max_all_elbow_step_mm = max_all_elbow_step_mm.max(step_mm);
                        max_all_u_rot_step_deg = max_all_u_rot_step_deg.max(ang_deg);
                        if ik_pos_w > 0.01 {
                            if step_mm > max_ik_elbow_step_mm {
                                max_ik_elbow_step_mm = step_mm;
                                max_ik_elbow_step_frame = playing_frames;
                            }
                            if ang_deg > max_ik_u_rot_step_deg {
                                max_ik_u_rot_step_deg = ang_deg;
                                max_ik_u_rot_step_frame = playing_frames;
                            }
                        }
                    }
                }
                prev_elbow = Some(el_v);
                prev_u_rot = Some(u_q);
                if playing_frames >= 240 {
                    break;
                }
            }
        }
        assert!(
            ik_active_frames >= 100,
            "{label}: expected >= 100 active IK frames, got {ik_active_frames}"
        );
        assert!(
            max_ik_elbow_step_mm < 42.0,
            "{label}: active-IK elbow snap detected: {max_ik_elbow_step_mm:.1} mm at f{max_ik_elbow_step_frame} (max_all={max_all_elbow_step_mm:.1} mm)"
        );
        assert!(
            max_ik_u_rot_step_deg < 9.5,
            "{label}: active-IK upper-arm snap detected: {max_ik_u_rot_step_deg:.1} deg at f{max_ik_u_rot_step_frame} (max_all={max_all_u_rot_step_deg:.1} deg)"
        );
        assert!(
            max_all_elbow_step_mm < 45.0 && max_all_u_rot_step_deg < 10.0,
            "{label}: all-frame discontinuity: el_step={max_all_elbow_step_mm:.1} mm u_step={max_all_u_rot_step_deg:.1} deg"
        );
        // When initiator is at least as tall as (or near) target, target's kneeling mouth sits
        // below initiator's shoulder so the elbow must remain strictly below shoulder level.
        // Only extreme shorter-initiator -> taller-target overhead reaches may elevate the elbow.
        let max_allowed_el_dz = if init_skel.shoulder_height_mm + 80 >= targ_skel.shoulder_height_mm
        {
            -0.10
        } else {
            0.20
        };
        assert!(
            worst_elbow_dz < max_allowed_el_dz,
            "{label}: elbow rose above anatomical ceiling ({max_allowed_el_dz:.2} m): worst_el_dz={worst_elbow_dz:.3} m at f{worst_elbow_dz_frame}"
        );
        // Note: on `6'5"` -> kneeling `5'0"`, a natural `-30°` downward pouring tilt places the
        // wrist `~8 cm` above the tilted-back mouth (`~16–17 cm` above skull-base `SKEL_Head`),
        // whereas an inverted overhead hand flip pushes `ha_above_hd > 0.25 m` and `el_dz > 0`.
        assert!(
            worst_hand_above_head < 0.19,
            "{label}: hand flipped above partner forehead: worst_ha_above_hd={worst_hand_above_head:.3} m at f{worst_hand_above_head_frame} (el_dz={worst_elbow_dz:.3})"
        );
    }
}
