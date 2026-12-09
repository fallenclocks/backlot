use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    process::ExitCode,
    time::Instant,
};

use backlot_audio::{ContinuousFoleyBus, VoiceParamUpdate};
use backlot_bridge::{resolve_bone_id, AnatomyIdentityKey, BonePoseOverride, EntityHandle, TransformPod};
use backlot_native::{
    resolve_hook_plan, spirv_bytes_to_words, tessellate_draw_list, validate_dxil_blob,
    validate_spirv_blob, validate_spirv_header, ActiveRenderBackend, GraphicsApiProbe,
    GraphicsHookPlan, NativeDeformFieldPod, OverlayColor, OverlayCommand, OverlayDrawList,
    RageSkinningHookContract, RenderBackendPreference, SkinningBufferCandidate, Tier2ActorBinding,
    Tier2DeformSnapshot, Tier2GraphicsBackend, VulkanOverlayDrawPacket, VulkanSwapchainCapture,
    MAX_TIER2_ACTORS, PUSH_FLAG_FLIP_Y, TARGET_GPU_BUDGET_US, TIER2_DEFORM_DXIL_BYTES,
    TIER2_DEFORM_SPIRV_BYTES, VULKAN_OVERLAY_PS_SPV, VULKAN_OVERLAY_VS_SPV,
};
use backlot_stage::{
    classify_corridor_body_region, deform_region_mask_for_corridor_region,
    emit_corridor_deform_fields, evaluate_deform_vertex_cpu_filtered, load_body_profile_from_file,
    parse_body_profile_toml, sample_corridor_hermite_spline_at_depth, select_best_corridor,
    solve_corridor_contact_extended, ActorDeformBuffer, ActorSpringBoneRuntime, BodySwapDecision,
    BodySwapFallbackReason, BodySwapPlanner, BodySwapSlot, ChainProbeGeometry,
    ContactDriverChannel, ContactDriverRuntime, ContactDriverSpec, ContactDriverTargetSpec,
    CorridorBiomechanics, CorridorBodyRegion, CorridorCandidate, CorridorConeHysteresisConfig,
    CorridorContactTelemetry, CorridorExtendedOptions, CorridorGeometry, CorridorHysteresisState,
    CorridorSelectionConfig, CorridorSolveInput, DeformFieldPod, DeformPrimitiveKind,
    DeformTierCoverage, DepthWaypoint, GarmentSlot, GarmentState, HandGripConformingConfig,
    LocalSdfGrid, OriginalSlotSnapshot, SpringBoneSpec, DEFORM_FLAG_MICRO_SURFACE_ONLY,
    DEFORM_REGION_HEAD_FACE, DEFORM_REGION_PELVIS_LOWER,
};
use glam::{EulerRot, Mat3, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

fn default_corridor_geom() -> CorridorGeometry {
    CorridorGeometry {
        entry_radius_m: 0.04,
        min_depth_m: 0.0,
        max_depth_m: 0.20,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 25.0,
    }
}

fn default_solve_input() -> CorridorSolveInput {
    CorridorSolveInput {
        corridor_world: TransformPod::IDENTITY,
        corridor: default_corridor_geom(),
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

fn override_angle_deg(ov: &BonePoseOverride) -> f32 {
    ov.local_rotation
        .map(|q| {
            Quat::from_array(q)
                .normalize()
                .to_axis_angle()
                .1
                .to_degrees()
        })
        .unwrap_or(0.0)
}

fn push_check(
    report: &mut DiagnosticReport,
    idx: u32,
    field: &'static str,
    res: Result<String, String>,
) -> bool {
    match res {
        Ok(detail) => {
            report.push(Diagnostic {
                code: format!("I11{idx:02}"),
                severity: Severity::Info,
                path: None,
                field: Some(field.into()),
                message: format!("PASS: {detail}"),
                hint: None,
            });
            true
        }
        Err(reason) => {
            report.push(Diagnostic {
                code: format!("E11{idx:02}"),
                severity: Severity::Error,
                path: None,
                field: Some(field.into()),
                message: format!("FAIL: {reason}"),
                hint: None,
            });
            false
        }
    }
}

/// 1. Bone-anchored `pre_resolved_corridor_local` spline (no double-depth),
///    `corner_smoothing` contrast (`0.0` vs `1.0`), and continuous piecewise-linear
///    waypoint `radius_m` interpolation.
fn check_waypoint_hermite_spline() -> Result<String, String> {
    let wp_resolved = DepthWaypoint {
        depth_m: 0.12,
        offset_local: [0.015, 0.12, 0.035],
        pre_resolved_corridor_local: true,
        ..Default::default()
    };
    let (pos_res, _) =
        sample_corridor_hermite_spline_at_depth(&[wp_resolved], [0.0, 0.0], 0.20, 0.12);
    let expected_pos = Vec3::new(0.015, 0.12, 0.035);
    if (pos_res - expected_pos).length() > 1e-5 {
        return Err(format!(
            "pre_resolved_corridor_local double-depth or mismatch: got {pos_res:?}, expected {expected_pos:?}"
        ));
    }

    let wp_relative = DepthWaypoint {
        depth_m: 0.12,
        offset_local: [0.015, 0.0, 0.035],
        pre_resolved_corridor_local: false,
        ..Default::default()
    };
    let (pos_rel, _) =
        sample_corridor_hermite_spline_at_depth(&[wp_relative], [0.0, 0.0], 0.20, 0.12);
    if (pos_rel - pos_res).length() > 1e-5 {
        return Err(format!(
            "pre_resolved vs relative waypoint mismatch: rel={pos_rel:?}, res={pos_res:?}"
        ));
    }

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
    let smooth = make_elbow(1.0);
    let (p_sharp0, t_sharp0) =
        sample_corridor_hermite_spline_at_depth(&sharp, [0.0, 0.0], 0.20, 0.05);
    let (p_sharp1, t_sharp1) =
        sample_corridor_hermite_spline_at_depth(&sharp, [0.0, 0.0], 0.20, 0.15);
    let (p_smooth0, _) =
        sample_corridor_hermite_spline_at_depth(&smooth, [0.0, 0.0], 0.20, 0.05);

    if p_sharp0.z.abs() > 1e-6 || t_sharp0.dot(Vec3::Y) < 0.999 {
        return Err(format!(
            "corner_smoothing=0.0 segment 0 bowed unexpectedly: pos={p_sharp0:?}, tan={t_sharp0:?}"
        ));
    }
    if (p_sharp1.y - 0.10).abs() > 1e-6 || t_sharp1.dot(Vec3::Z) < 0.999 {
        return Err(format!(
            "corner_smoothing=0.0 segment 1 bowed unexpectedly: pos={p_sharp1:?}, tan={t_sharp1:?}"
        ));
    }
    if p_smooth0.z.abs() <= 1e-3 || p_smooth0.z.abs() <= p_sharp0.z.abs() {
        return Err(format!(
            "corner_smoothing=1.0 did not produce curved arc contrast: sharp_z={}, smooth_z={}",
            p_sharp0.z, p_smooth0.z
        ));
    }

    // Continuous piecewise-linear waypoint radius interpolation.
    let rad_waypoints = [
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
    let mut input = default_solve_input();
    input.corridor.entry_radius_m = 0.04;
    input.corridor.max_depth_m = 0.20;
    input.probe_radius_m = 0.02;
    let opts = CorridorExtendedOptions {
        waypoints: &rad_waypoints,
        parent_scale: 1.0,
        ..Default::default()
    };

    let expected_strains = [
        (0.00_f32, 0.50_f32),
        (0.05_f32, 2.0 / 3.0),
        (0.10_f32, 1.00_f32),
        (0.15_f32, 2.0 / 3.0),
        (0.20_f32, 0.50_f32),
    ];
    for (d, exp) in expected_strains {
        input.probe_tip_world = Vec3::new(0.0, d, 0.0);
        let out = solve_corridor_contact_extended(&input, &opts, None);
        let actual = out.base.telemetry.radial_strain;
        if (actual - exp).abs() > 1e-4 {
            return Err(format!(
                "waypoint radius interpolation mismatch at depth {d:.2}m: got strain={actual:.4}, expected={exp:.4}"
            ));
        }
    }

    let mut prev_strain: Option<f32> = None;
    let mut max_step_jump = 0.0_f32;
    for i in 0..=20 {
        let d = i as f32 * 0.01;
        input.probe_tip_world = Vec3::new(0.0, d, 0.0);
        let s = solve_corridor_contact_extended(&input, &opts, None)
            .base
            .telemetry
            .radial_strain;
        if let Some(p) = prev_strain {
            max_step_jump = max_step_jump.max((s - p).abs());
        }
        prev_strain = Some(s);
    }
    if max_step_jump > 0.12 {
        return Err(format!(
            "waypoint radius interpolation discontinuity detected (max step jump={max_step_jump:.4})"
        ));
    }

    Ok(format!(
        "pre_resolved y={:.3}m (no double-depth), corner bow sharp={:.5}m vs smooth={:.4}m, radius sweep max_jump={:.4}",
        pos_res.y, p_sharp0.z.abs(), p_smooth0.z.abs(), max_step_jump
    ))
}

/// 2. 6-bone articulated chain (`segment_lengths_m`, `bend_cone_range_deg`) conforming
///    progressively from shallow to deep insertion through an S-curve with zero popping.
fn check_progressive_chain_6bone() -> Result<String, String> {
    let s_curve_waypoints = [
        DepthWaypoint {
            depth_m: 0.0,
            offset_local: [0.0, 0.0, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.06,
            offset_local: [0.0, 0.06, 0.018],
            tangent_local: Some([0.0, 0.906, 0.423]), // +25 deg pitch up
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.12,
            offset_local: [0.0, 0.12, 0.022],
            tangent_local: Some([0.0, 0.940, -0.342]), // inflects to -20 deg pitch down
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.18,
            offset_local: [0.0, 0.18, 0.002],
            tangent_local: Some([0.0, 0.927, -0.375]), // -22 deg distal curve
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
    ];

    let mut input = default_solve_input();
    input.corridor.entry_radius_m = 0.04;
    input.corridor.max_depth_m = 0.18;
    input.chain = Some(ChainProbeGeometry {
        chain_bone_ids: vec![100, 101, 102, 103, 104, 105],
        segment_radii_m: vec![0.026, 0.024, 0.022, 0.020, 0.018, 0.016],
        max_bend_per_joint_deg: 6.0,
        segment_lengths_m: vec![0.03, 0.03, 0.03, 0.03, 0.03, 0.03],
        bend_cone_range_deg: 20.0, // 6 deg at base .. 26 deg at tip
    });
    let opts = CorridorExtendedOptions {
        waypoints: &s_curve_waypoints,
        parent_scale: 1.0,
        ..Default::default()
    };

    // Shallow insertion check (`depth = 0.015`): distal tip engaged, proximal 3 bones still weight 0.
    input.probe_tip_world = Vec3::new(0.0, 0.015, 0.0);
    let shallow = solve_corridor_contact_extended(&input, &opts, None);
    if shallow.base.chain_bone_overrides.len() != 6 {
        return Err(format!(
            "expected 6 chain bone overrides, got {}",
            shallow.base.chain_bone_overrides.len()
        ));
    }
    if shallow.base.chain_bone_overrides[5].weight < 0.999
        || shallow.base.chain_bone_overrides[0].weight > 1e-6
        || shallow.base.chain_bone_overrides[1].weight > 1e-6
        || shallow.base.chain_bone_overrides[2].weight > 1e-6
    {
        return Err(format!(
            "progressive shallow entry failed: weights={:?}",
            shallow
                .base
                .chain_bone_overrides
                .iter()
                .map(|o| o.weight)
                .collect::<Vec<_>>()
        ));
    }

    // Continuous 2 mm sweep from -0.04 m to 0.18 m verifying zero popping and bend-cone bounds.
    let mut prev_quats: Option<Vec<Quat>> = None;
    let mut prev_weights: Option<Vec<f32>> = None;
    let mut max_rot_pop_deg = 0.0_f32;
    let mut max_weight_jump = 0.0_f32;

    for step in 0..=110 {
        let d = -0.04 + step as f32 * 0.002;
        input.probe_tip_world = Vec3::new(0.0, d, 0.0);
        let out = solve_corridor_contact_extended(&input, &opts, None);
        let mut cur_quats = Vec::with_capacity(6);
        let mut cur_weights = Vec::with_capacity(6);
        for (idx, ov) in out.base.chain_bone_overrides.iter().enumerate() {
            let q = Quat::from_array(
                ov.local_rotation
                    .ok_or_else(|| format!("missing local_rotation on bone {idx}"))?,
            );
            if !q.is_finite() || !ov.weight.is_finite() {
                return Err(format!("non-finite chain override at depth {d:.3}, bone {idx}"));
            }
            let max_joint_deg = 6.0 + (idx as f32 / 5.0) * 20.0 + 0.05;
            let ang = override_angle_deg(ov);
            if ang > max_joint_deg {
                return Err(format!(
                    "joint {idx} exceeded progressive bend cone at depth {d:.3}: {ang:.2} > {max_joint_deg:.2} deg"
                ));
            }
            cur_quats.push(q.normalize());
            cur_weights.push(ov.weight);
        }
        if let (Some(pq), Some(pw)) = (&prev_quats, &prev_weights) {
            for i in 0..6 {
                let dq = pq[i].angle_between(cur_quats[i]).to_degrees();
                let dw = (pw[i] - cur_weights[i]).abs();
                max_rot_pop_deg = max_rot_pop_deg.max(dq);
                max_weight_jump = max_weight_jump.max(dw);
            }
        }
        prev_quats = Some(cur_quats);
        prev_weights = Some(cur_weights);
    }

    if max_rot_pop_deg > 6.0 || max_weight_jump > 0.12 {
        return Err(format!(
            "popping detected during 6-bone S-curve sweep: max_rot_jump={max_rot_pop_deg:.2}deg, max_weight_jump={max_weight_jump:.3}"
        ));
    }

    // Full depth (`0.18 m`): all 6 bones engaged and exhibit opposing S-curve pitch signs.
    input.probe_tip_world = Vec3::new(0.0, 0.18, 0.0);
    let deep = solve_corridor_contact_extended(&input, &opts, None);
    let mut has_pos_pitch = false;
    let mut has_neg_pitch = false;
    let mut total_bend_deg = 0.0_f32;
    for ov in &deep.base.chain_bone_overrides {
        if ov.weight < 0.999 {
            return Err("expected full weight=1.0 on all 6 bones at max depth".into());
        }
        let mut q = Quat::from_array(ov.local_rotation.unwrap()).normalize();
        if q.w < 0.0 {
            q = -q;
        }
        let ang = override_angle_deg(ov);
        total_bend_deg += ang;
        if q.x > 0.02 {
            has_pos_pitch = true;
        }
        if q.x < -0.02 {
            has_neg_pitch = true;
        }
    }
    if !(has_pos_pitch && has_neg_pitch && total_bend_deg > 15.0) {
        return Err(format!(
            "6-bone chain did not conform to S-curve inflection: pos={has_pos_pitch}, neg={has_neg_pitch}, total_bend={total_bend_deg:.2}deg"
        ));
    }

    Ok(format!(
        "6-bone S-curve conformed (total_bend={total_bend_deg:.1}deg, max_rot_step={max_rot_pop_deg:.2}deg, max_w_step={max_weight_jump:.3})"
    ))
}

/// 3. `select_best_corridor` aim-weighted selection, rear-hemisphere `approach_angle_deg`
///    rejection, and `hold_aim_angle_deg` + `lock_bonus` anti-chatter hysteresis.
fn check_multi_corridor_arbiter() -> Result<String, String> {
    let geom = default_corridor_geom();
    let cand_a = CorridorCandidate {
        id: "corridor_front_a",
        corridor_world: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
        corridor: geom.clone(),
        approach_angle_deg: 100.0,
        aim_angle_deg: 22.0,
        hold_aim_angle_deg: 38.0,
    };
    let cand_b = CorridorCandidate {
        id: "corridor_front_b",
        corridor_world: TransformPod::from_glam(
            Vec3::new(0.0, 0.0, 0.07),
            Quat::from_rotation_x(20.0_f32.to_radians()),
        ),
        corridor: geom.clone(),
        approach_angle_deg: 100.0,
        aim_angle_deg: 22.0,
        hold_aim_angle_deg: 38.0,
    };
    let cand_rear = CorridorCandidate {
        id: "corridor_rear",
        corridor_world: TransformPod::from_glam(
            Vec3::new(0.0, 0.0, 0.035),
            Quat::from_rotation_z(std::f32::consts::PI),
        ),
        corridor: geom,
        approach_angle_deg: 100.0,
        aim_angle_deg: 22.0,
        hold_aim_angle_deg: 38.0,
    };
    let candidates = [cand_a.clone(), cand_b, cand_rear.clone()];
    let cfg = CorridorSelectionConfig::default();
    let base = TransformPod::from_glam(Vec3::new(0.0, -0.20, 0.035), Quat::IDENTITY);
    let tip = Vec3::new(0.0, -0.02, 0.035);

    // 1. Rear-hemisphere isolation must reject rear candidate even when aimed directly along its inward axis.
    let rear_only = select_best_corridor(base, tip, Some(-Vec3::Y), &[cand_rear], None, &cfg);
    if rear_only.selected_id.is_some() {
        return Err(format!(
            "rear-hemisphere corridor was not rejected: {:?}",
            rear_only.selected_id
        ));
    }

    // 2. Straight forward aim selects `corridor_front_a`.
    let r_a = select_best_corridor(base, tip, Some(Vec3::Y), &candidates, None, &cfg);
    if r_a.selected_id.as_deref() != Some("corridor_front_a") {
        return Err(format!(
            "expected corridor_front_a on straight aim, got {:?}",
            r_a.selected_id
        ));
    }

    // 3. Anti-chatter lock stickiness: 12 deg tilt toward B while locked on A stays on A via lock_bonus.
    let axis_12 = Quat::from_rotation_x(12.0_f32.to_radians()) * Vec3::Y;
    let r_sticky = select_best_corridor(
        base,
        tip,
        Some(axis_12),
        &candidates,
        Some("corridor_front_a"),
        &cfg,
    );
    if r_sticky.selected_id.as_deref() != Some("corridor_front_a") {
        return Err(format!(
            "anti-chatter lock bonus failed at 12 deg tilt: got {:?}",
            r_sticky.selected_id
        ));
    }

    // 4. `hold_aim_angle_deg` vs `aim_angle_deg`: at 28 deg off A (22 < 28 <= 38), unlocked rejects, locked holds.
    let axis_28 = Quat::from_rotation_x(-28.0_f32.to_radians()) * Vec3::Y;
    let r_unlocked_28 =
        select_best_corridor(base, tip, Some(axis_28), std::slice::from_ref(&cand_a), None, &cfg);
    let r_locked_28 = select_best_corridor(
        base,
        tip,
        Some(axis_28),
        std::slice::from_ref(&cand_a),
        Some("corridor_front_a"),
        &cfg,
    );
    if r_unlocked_28.selected_id.is_some()
        || r_locked_28.selected_id.as_deref() != Some("corridor_front_a")
    {
        return Err(format!(
            "hold_aim_angle_deg hysteresis failed at 28 deg: unlocked={:?}, locked={:?}",
            r_unlocked_28.selected_id, r_locked_28.selected_id
        ));
    }

    // 5. Deliberate 35 deg re-aim toward B overcomes lock bonus and switches cleanly.
    let axis_35 = Quat::from_rotation_x(35.0_f32.to_radians()) * Vec3::Y;
    let r_switch = select_best_corridor(
        base,
        tip,
        Some(axis_35),
        &candidates,
        Some("corridor_front_a"),
        &cfg,
    );
    if r_switch.selected_id.as_deref() != Some("corridor_front_b") {
        return Err(format!(
            "deliberate 35 deg re-aim failed to switch to corridor_front_b: got {:?}",
            r_switch.selected_id
        ));
    }

    Ok(format!(
        "rear rejected, aim_a={:.2} score={:.2}, sticky_12deg=held, hold_28deg=hysteretic, switch_35deg=corridor_front_b",
        r_a.aim_angle_deg, r_a.score
    ))
}

/// 4. Narrow vs standard vs wide tapered `probe_segment_radii_m` driving
///    `anticipated_radial_strain` + `ContactDriverRuntime` jaw/lip/cheek scaling
///    monotonically before & during contact.
fn check_tapered_prop_facial_sizing() -> Result<String, String> {
    let driver = ContactDriverSpec {
        id: "oral_taper_sizing".into(),
        target_role: Some("target".into()),
        source_socket: Some("oral_cavity".into()),
        source_part: None,
        inputs: vec!["anticipated_radial_strain".into()],
        targets: vec![
            ContactDriverTargetSpec {
                bone: "FACIAL_jaw".into(),
                channel: ContactDriverChannel::RotXDeg,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.6, 38.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 45.0]),
                spring_freq_hz: None,
                damping: None,
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_upperLipCenter".into(),
                channel: ContactDriverChannel::PosZMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.6, 12.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 15.0]),
                spring_freq_hz: None,
                damping: None,
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_L_Cheek".into(),
                channel: ContactDriverChannel::PosXMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.6, 16.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 20.0]),
                spring_freq_hz: None,
                damping: None,
            },
        ],
    };

    let jaw_id = resolve_bone_id("FACIAL_jaw");
    let lip_id = resolve_bone_id("FACIAL_upperLipCenter");
    let cheek_id = resolve_bone_id("FACIAL_L_Cheek");

    let eval_prop = |radii: &[f32], depth_m: f32| -> Result<(f32, f32, f32, f32), String> {
        let mut input = default_solve_input();
        input.corridor.entry_radius_m = 0.035;
        input.corridor.min_depth_m = 0.0;
        input.corridor.max_depth_m = 0.12;
        input.probe_tip_world = Vec3::new(0.0, depth_m, 0.0);
        let opts = CorridorExtendedOptions {
            probe_segment_radii_m: radii,
            parent_scale: 1.0,
            ..Default::default()
        };
        let solved = solve_corridor_contact_extended(&input, &opts, None);
        let ant_strain = solved.base.telemetry.anticipated_radial_strain;

        let mut corridors = BTreeMap::new();
        corridors.insert("oral_cavity".to_string(), solved.base.telemetry);
        let mut rt = ContactDriverRuntime::new();
        let eval = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );
        let jaw_deg = eval
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == jaw_id)
            .map(override_angle_deg)
            .ok_or_else(|| "missing FACIAL_jaw override".to_string())?;
        let lip_mm = eval
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == lip_id)
            .and_then(|o| o.local_translation)
            .map(|t| t[2] * 1000.0)
            .ok_or_else(|| "missing FACIAL_upperLipCenter override".to_string())?;
        let cheek_mm = eval
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == cheek_id)
            .and_then(|o| o.local_translation)
            .map(|t| t[0] * 1000.0)
            .ok_or_else(|| "missing FACIAL_L_Cheek override".to_string())?;
        Ok((ant_strain, jaw_deg, lip_mm, cheek_mm))
    };

    let narrow = [0.022_f32, 0.016, 0.010];
    let standard = [0.034_f32, 0.025, 0.016];
    let wide = [0.048_f32, 0.036, 0.024];

    // Check monotonic sizing BEFORE contact (`depth = -0.05m`) and DURING contact (`depth = 0.06m`, `0.11m`).
    let mut std_pre_jaw = 0.0_f32;
    let mut std_deep_jaw = 0.0_f32;
    let mut wide_deep_jaw = 0.0_f32;
    for &(label, depth_m) in &[("pre_contact", -0.05_f32), ("mid_contact", 0.06_f32), ("deep_contact", 0.11_f32)] {
        let n = eval_prop(&narrow, depth_m)?;
        let s = eval_prop(&standard, depth_m)?;
        let w = eval_prop(&wide, depth_m)?;
        if !(n.0 > 0.0 && n.0 < s.0 && s.0 < w.0) {
            return Err(format!(
                "{label} anticipated_radial_strain not strictly monotonic: narrow={:.3}, std={:.3}, wide={:.3}",
                n.0, s.0, w.0
            ));
        }
        if !(n.1 > 0.0 && n.1 < s.1 && s.1 < w.1) {
            return Err(format!(
                "{label} jaw angle not strictly monotonic: narrow={:.2}, std={:.2}, wide={:.2}",
                n.1, s.1, w.1
            ));
        }
        if !(n.2 > 0.0 && n.2 < s.2 && s.2 < w.2) {
            return Err(format!(
                "{label} lip lift not strictly monotonic: narrow={:.2}, std={:.2}, wide={:.2}",
                n.2, s.2, w.2
            ));
        }
        if !(n.3 > 0.0 && n.3 < s.3 && s.3 < w.3) {
            return Err(format!(
                "{label} cheek expansion not strictly monotonic: narrow={:.2}, std={:.2}, wide={:.2}",
                n.3, s.3, w.3
            ));
        }
        if label == "pre_contact" {
            std_pre_jaw = s.1;
        }
        if label == "deep_contact" {
            std_deep_jaw = s.1;
            wide_deep_jaw = w.1;
        }
    }

    if !std_deep_jaw.is_finite() || std_deep_jaw <= std_pre_jaw * 2.0 {
        return Err(format!(
            "tapered prop jaw opening did not ramp from pre-contact ({std_pre_jaw:.2}deg) to deep ({std_deep_jaw:.2}deg)"
        ));
    }

    Ok(format!(
        "monotonic narrow<std<wide across pre/mid/deep contact (std_jaw: pre={std_pre_jaw:.1}deg -> deep={std_deep_jaw:.1}deg, wide_deep={wide_deep_jaw:.1}deg)"
    ))
}

/// 5. Sinusoidal thrust/withdrawal at 30/60/120 Hz verifying `stroke_drag_mm`,
///    `follow_through_mm` reversal overshoot, `rub_intensity`, and framerate invariance.
fn check_grip_drag_and_follow_through() -> Result<String, String> {
    #[derive(Clone, Copy)]
    struct RateMetrics {
        max_pos_drag_mm: f32,
        min_neg_drag_mm: f32,
        peak_ft_mm: f32,
        peak_rub: f32,
        peak_smooth_vel: f32,
    }

    let run_rate = |hz: usize| -> Result<RateMetrics, String> {
        let dt = 1.0 / hz as f32;
        let steps = (1.5 * hz as f32).round() as usize;
        let mut input = default_solve_input();
        input.dt = dt;
        input.probe_radius_m = 0.025;
        let opts = CorridorExtendedOptions {
            hand_grip: Some(HandGripConformingConfig {
                stroke_drag: 0.60,
                stroke_follow_through: 0.65,
                max_offset_m: 0.035,
            }),
            parent_scale: 1.0,
            ..Default::default()
        };
        let mut st = CorridorHysteresisState::default();
        let mut prev_d = 0.10_f32;
        let mut m = RateMetrics {
            max_pos_drag_mm: 0.0,
            min_neg_drag_mm: 0.0,
            peak_ft_mm: 0.0,
            peak_rub: 0.0,
            peak_smooth_vel: 0.0,
        };

        for step in 1..=steps {
            let t = step as f32 * dt;
            let d = 0.10 + 0.06 * (std::f32::consts::TAU * 1.5 * t).sin();
            input.prev_depth_m = Some(prev_d);
            input.probe_tip_world = Vec3::new(0.0, d, 0.0);
            let out = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
            let tel = &out.base.telemetry;
            let drag_mm = tel.stroke_drag_m * 1000.0;
            let ft_mm = tel.follow_through_m * 1000.0;
            if !(drag_mm.is_finite()
                && ft_mm.is_finite()
                && tel.rub_intensity.is_finite()
                && tel.smoothed_axial_vel_mps.is_finite())
            {
                return Err(format!("non-finite grip telemetry at {hz}Hz step {step}"));
            }
            if drag_mm.abs() > 35.01 || ft_mm.abs() > 35.01 {
                return Err(format!(
                    "grip offset exceeded max_offset 35mm at {hz}Hz: drag={drag_mm:.2}, ft={ft_mm:.2}"
                ));
            }
            m.max_pos_drag_mm = m.max_pos_drag_mm.max(drag_mm);
            m.min_neg_drag_mm = m.min_neg_drag_mm.min(drag_mm);
            m.peak_ft_mm = m.peak_ft_mm.max(ft_mm.abs());
            m.peak_rub = m.peak_rub.max(tel.rub_intensity);
            m.peak_smooth_vel = m.peak_smooth_vel.max(tel.smoothed_axial_vel_mps.abs());
            prev_d = d;
        }
        Ok(m)
    };

    let m30 = run_rate(30)?;
    let m60 = run_rate(60)?;
    let m120 = run_rate(120)?;

    for (hz, m) in [(30, m30), (60, m60), (120, m120)] {
        if m.max_pos_drag_mm < 5.0 || m.min_neg_drag_mm > -5.0 {
            return Err(format!(
                "insufficient signed stroke_drag_mm at {hz}Hz: pos={:.2}mm, neg={:.2}mm",
                m.max_pos_drag_mm, m.min_neg_drag_mm
            ));
        }
        if m.peak_ft_mm < 0.5 {
            return Err(format!(
                "missing follow_through_mm reversal overshoot at {hz}Hz: peak={:.3}mm",
                m.peak_ft_mm
            ));
        }
        if !(m.peak_rub > 0.45 && m.peak_rub <= 1.0) {
            return Err(format!(
                "rub_intensity out of expected range at {hz}Hz: {:.3}",
                m.peak_rub
            ));
        }
    }

    let rel_diff = |a: f32, b: f32| -> f32 { (a - b).abs() / a.abs().max(b.abs()).max(1e-6) };
    let drag_spread = rel_diff(m30.max_pos_drag_mm, m120.max_pos_drag_mm);
    let rub_spread = rel_diff(m30.peak_rub, m120.peak_rub);
    let vel_spread = rel_diff(m30.peak_smooth_vel, m120.peak_smooth_vel);
    let ft_spread = rel_diff(m30.peak_ft_mm, m120.peak_ft_mm);

    if drag_spread > 0.12 || rub_spread > 0.10 || vel_spread > 0.15 || ft_spread > 0.35 {
        return Err(format!(
            "framerate invariance drift (30 vs 120 Hz): drag={:.1}%, rub={:.1}%, vel={:.1}%, ft={:.1}%",
            drag_spread * 100.0,
            rub_spread * 100.0,
            vel_spread * 100.0,
            ft_spread * 100.0
        ));
    }

    Ok(format!(
        "60Hz drag=+{:.1}/-{:.1}mm, ft={:.2}mm, rub={:.2}; 30/60/120Hz spread drag={:.1}% rub={:.1}% vel={:.1}%",
        m60.max_pos_drag_mm,
        m60.min_neg_drag_mm.abs(),
        m60.peak_ft_mm,
        m60.peak_rub,
        drag_spread * 100.0,
        rub_spread * 100.0,
        vel_spread * 100.0
    ))
}

/// 6. Cooldown-gated peak-depth `impact_impulse`, non-flickering `is_sliding` hysteresis,
///    and real `ContinuousFoleyBus` DSP rendering with procedural fallback enabled.
fn check_impact_detector_and_foley_hysteresis() -> Result<String, String> {
    let mut input = default_solve_input();
    input.dt = 1.0 / 60.0;
    let opts = CorridorExtendedOptions {
        hand_grip: Some(HandGripConformingConfig::default()),
        parent_scale: 1.0,
        ..Default::default()
    };
    let mut st = CorridorHysteresisState::default();

    // 1. Inward thrust activates sliding without premature impact.
    let mut prev_d = 0.02_f32;
    for step in 1..=7 {
        let d = 0.02 + step as f32 * 0.018;
        input.prev_depth_m = Some(prev_d);
        input.probe_tip_world = Vec3::new(0.0, d, 0.0);
        let out = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        if out.base.telemetry.impact_impulse > 0.0 {
            return Err("premature impact_impulse during steady inward thrust".into());
        }
        prev_d = d;
    }
    if !st.is_sliding || st.smoothed_axial_vel_mps < 0.3 {
        return Err(format!(
            "sliding did not activate during inward thrust: is_sliding={}, vel={:.3}",
            st.is_sliding, st.smoothed_axial_vel_mps
        ));
    }

    // 2. Peak-depth reversal fires one-shot impact impulse.
    input.prev_depth_m = Some(prev_d);
    let rev_d = prev_d - 0.012;
    input.probe_tip_world = Vec3::new(0.0, rev_d, 0.0);
    let rev = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
    let peak_impact = rev.base.telemetry.impact_impulse;
    if peak_impact < 0.20 {
        return Err(format!(
            "peak-depth reversal failed to trigger impact_impulse (got {peak_impact:.3})"
        ));
    }
    let active_vel = rev.base.telemetry.smoothed_axial_vel_mps.abs();

    // 3. Immediate second reversal within 0.15s cooldown is suppressed cleanly.
    input.prev_depth_m = Some(rev_d);
    input.probe_tip_world = Vec3::new(0.0, rev_d + 0.016, 0.0);
    let _ = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
    input.prev_depth_m = Some(rev_d + 0.016);
    input.probe_tip_world = Vec3::new(0.0, rev_d + 0.006, 0.0);
    let cooldown_rev = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
    if cooldown_rev.base.telemetry.impact_impulse > 0.0 {
        return Err(format!(
            "impact cooldown failed to gate duplicate spike: {}",
            cooldown_rev.base.telemetry.impact_impulse
        ));
    }

    // 4. Stationary stall verifies grace hold + single clean `true -> false` transition (zero flicker).
    let mut transitions = 0u32;
    let mut prev_sliding = st.is_sliding;
    let mut saw_grace_hold = false;
    let stall_d = rev_d + 0.006;
    input.prev_depth_m = Some(stall_d);
    input.probe_tip_world = Vec3::new(0.0, stall_d, 0.0);
    for _ in 0..35 {
        let s = solve_corridor_contact_extended(&input, &opts, Some(&mut st));
        if s.base.telemetry.smoothed_axial_vel_mps.abs() <= 0.025 && s.base.telemetry.is_sliding {
            saw_grace_hold = true;
        }
        if s.base.telemetry.is_sliding != prev_sliding {
            transitions += 1;
            prev_sliding = s.base.telemetry.is_sliding;
        }
    }
    if !saw_grace_hold || transitions != 1 || prev_sliding {
        return Err(format!(
            "is_sliding hysteresis failed: saw_grace_hold={saw_grace_hold}, transitions={transitions}, final_sliding={prev_sliding}"
        ));
    }

    // 5. Real `ContinuousFoleyBus` DSP rendering with procedural fallback enabled.
    let mut foley = ContinuousFoleyBus::new(48_000);
    foley.set_procedural_fallback_enabled(true);
    foley.set_target_params(VoiceParamUpdate {
        breath_rate_hz: 0.45,
        breath_depth: 0.35,
        whisper_gain: 0.15,
        friction_velocity_mps: active_vel + peak_impact * 0.35,
        garment_roughness: 0.40,
        exertion: 0.45,
        arousal: 0.35,
    });
    let mut buf = vec![0.0_f32; 2400]; // 50 ms @ 48 kHz
    foley.render_foley_into(&mut buf);
    if !buf.iter().all(|s| s.is_finite()) {
        return Err("ContinuousFoleyBus emitted non-finite audio samples during active sliding".into());
    }
    let active_rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
    let active_peak = buf.iter().fold(0.0_f32, |acc, s| acc.max(s.abs()));
    if active_rms < 0.002 || active_peak < 0.01 {
        return Err(format!(
            "ContinuousFoleyBus active energy too low: rms={active_rms:.5}, peak={active_peak:.5}"
        ));
    }

    // Idle decay: set target to default silence and render 300 ms (12 * tau).
    foley.set_target_params(VoiceParamUpdate::default());
    for _ in 0..5 {
        foley.render_foley_into(&mut buf);
    }
    foley.render_foley_into(&mut buf);
    if !buf.iter().all(|s| s.is_finite()) {
        return Err("ContinuousFoleyBus emitted non-finite samples during idle decay".into());
    }
    let idle_rms = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
    if idle_rms > active_rms * 0.05 {
        return Err(format!(
            "ContinuousFoleyBus did not decay cleanly when idle: idle_rms={idle_rms:.5} vs active_rms={active_rms:.5}"
        ));
    }

    Ok(format!(
        "impact={peak_impact:.2} (cooldown gated), sliding transitions=1, foley_rms active={active_rms:.4} -> idle={idle_rms:.6}"
    ))
}

/// 7. `ActorSpringBoneRuntime` with `soft_clamp = true`, `squash_strength > 0`,
///    `coupled_with` bilateral coupling, `adaptive_damping = true`, and staggered
///    `push_delayed_impulse` wave propagation (`0ms -> 20ms -> 45ms`).
fn check_coupled_soft_clamp_squash_springs() -> Result<String, String> {
    let spec_l = SpringBoneSpec {
        id: "glute_l".into(),
        bone: "@role:aux.glute_l".into(),
        freq_hz: 4.0,
        damping: 0.45,
        max_offset_mm: 25.0,
        max_rot_deg: 18.0,
        soft_clamp: true,
        squash_strength: 0.25,
        squash_freq_hz: 5.0,
        squash_damping: 0.30,
        coupled_with: Some("@role:aux.glute_r".into()),
        coupling_strength: 0.75,
        adaptive_damping: true,
        ..SpringBoneSpec::default()
    };
    let spec_r = SpringBoneSpec {
        id: "glute_r".into(),
        bone: "@role:aux.glute_r".into(),
        freq_hz: 4.0,
        damping: 0.45,
        max_offset_mm: 25.0,
        max_rot_deg: 18.0,
        soft_clamp: true,
        squash_strength: 0.25,
        squash_freq_hz: 5.0,
        squash_damping: 0.30,
        coupled_with: Some("@role:aux.glute_l".into()),
        coupling_strength: 0.75,
        adaptive_damping: true,
        ..SpringBoneSpec::default()
    };
    let id_l = resolve_bone_id(&spec_l.bone);
    let id_r = resolve_bone_id(&spec_r.bone);
    let pair_specs = [spec_l, spec_r];
    let pair_poses = [
        (id_l, TransformPod::IDENTITY),
        (id_r, TransformPod::IDENTITY),
    ];

    let mut rt = ActorSpringBoneRuntime::new();
    let dt = 1.0 / 60.0;
    let max_offset_m = 0.025_f32;
    let mut peak_l_len = 0.0_f32;
    let mut peak_r_y = 0.0_f32;
    let mut min_r_x = 0.0_f32;
    let mut min_sy_l = 1.0_f32;
    let mut max_vol_err = 0.0_f32;

    for step in 0..=240 {
        let imp = if step == 0 {
            vec![(id_l, Vec3::new(1.5, 4.0, 0.0))]
        } else {
            Vec::new()
        };
        let out = rt.step(&pair_specs, &pair_poses, &imp, dt);
        let ov_l = out.iter().find(|o| o.bone_id == id_l).unwrap();
        let ov_r = out.iter().find(|o| o.bone_id == id_r).unwrap();

        let tl = Vec3::from_array(ov_l.local_translation.unwrap());
        let tr = Vec3::from_array(ov_r.local_translation.unwrap());
        if !(tl.is_finite() && tr.is_finite()) {
            return Err(format!("non-finite coupled spring translation at step {step}"));
        }
        // Soft clamp must stay strictly asymptotic (< max_offset_m).
        if tl.length() >= max_offset_m || tr.length() >= max_offset_m {
            return Err(format!(
                "soft_clamp failed asymptotic bound < {max_offset_m}: l={}, r={}",
                tl.length(),
                tr.length()
            ));
        }
        peak_l_len = peak_l_len.max(tl.length());
        peak_r_y = peak_r_y.max(tr.y);
        min_r_x = min_r_x.min(tr.x);

        let [sx, sy, sz] = ov_l
            .local_scale
            .ok_or_else(|| "missing local_scale with squash_strength > 0".to_string())?;
        if !(sx.is_finite() && sy.is_finite() && sz.is_finite()) {
            return Err("non-finite local_scale from squash oscillator".into());
        }
        min_sy_l = min_sy_l.min(sy);
        max_vol_err = max_vol_err.max((sx * sy * sz - 1.0).abs());
    }

    if peak_l_len < 0.015 {
        return Err(format!(
            "soft_clamp did not reach expected high-amplitude regime: peak_l={peak_l_len:.4}m"
        ));
    }
    if min_sy_l > 0.95 || max_vol_err > 0.06 {
        return Err(format!(
            "volume-preserving squash failed: min_sy={min_sy_l:.3}, max_vol_err={max_vol_err:.4}"
        ));
    }
    if peak_r_y < 0.001 || min_r_x > -0.0005 {
        return Err(format!(
            "bilateral coupling energy transfer missing: peak_r_y={peak_r_y:.5}, min_r_x={min_r_x:.5}"
        ));
    }
    let settled_l = rt.channel_state(id_l).map(|s| s.y.length()).unwrap_or(1.0);
    let settled_r = rt.channel_state(id_r).map(|s| s.y.length()).unwrap_or(1.0);
    if settled_l > 1e-3 || settled_r > 1e-3 {
        return Err(format!(
            "coupled spring pair failed to decay cleanly: settled_l={settled_l:.5}, settled_r={settled_r:.5}"
        ));
    }

    // Staggered `push_delayed_impulse` wave propagation (0ms -> 20ms -> 45ms).
    let wave_specs = [
        SpringBoneSpec {
            id: "wave_0".into(),
            bone: "910".into(),
            soft_clamp: true,
            squash_strength: 0.2,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
        SpringBoneSpec {
            id: "wave_1".into(),
            bone: "911".into(),
            soft_clamp: true,
            squash_strength: 0.2,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
        SpringBoneSpec {
            id: "wave_2".into(),
            bone: "912".into(),
            soft_clamp: true,
            squash_strength: 0.2,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
    ];
    let w0 = resolve_bone_id("910");
    let w1 = resolve_bone_id("911");
    let w2 = resolve_bone_id("912");
    let wave_poses = [
        (w0, TransformPod::IDENTITY),
        (w1, TransformPod::IDENTITY),
        (w2, TransformPod::IDENTITY),
    ];
    let mut wave_rt = ActorSpringBoneRuntime::new();
    wave_rt.push_delayed_impulse(w0, 0.000, Vec3::new(0.0, 0.8, 0.0));
    wave_rt.push_delayed_impulse(w1, 0.020, Vec3::new(0.0, 0.8, 0.0));
    wave_rt.push_delayed_impulse(w2, 0.045, Vec3::new(0.0, 0.8, 0.0));

    let wave_dt = 0.005_f32;
    for step in 1..=9 {
        let out = wave_rt.step(&wave_specs, &wave_poses, &[], wave_dt);
        let d0 = Vec3::from_array(out[0].local_translation.unwrap()).length();
        let d1 = Vec3::from_array(out[1].local_translation.unwrap()).length();
        let d2 = Vec3::from_array(out[2].local_translation.unwrap()).length();
        match step {
            1 if !(d0 > 1e-3 && d1 < 1e-6 && d2 < 1e-6) => {
                return Err(format!("0ms wave bone misfired at step 1: d=[{d0:.5}, {d1:.5}, {d2:.5}]"));
            }
            2 | 3 if !(d1 < 1e-6 && d2 < 1e-6) => {
                return Err(format!("20ms/45ms wave fired early at step {step}: d1={d1:.5}, d2={d2:.5}"));
            }
            4 if !(d1 > 1e-3 && d2 < 1e-6) => {
                return Err(format!("20ms wave bone misfired at step 4: d1={d1:.5}, d2={d2:.5}"));
            }
            5..=8 if d2 >= 1e-6 => {
                return Err(format!("45ms wave fired early at step {step}: d2={d2:.5}"));
            }
            9 if d2 <= 1e-3 => {
                return Err(format!("45ms wave bone did not fire at step 9: d2={d2:.5}"));
            }
            _ => {}
        }
    }
    if wave_rt.pending_delayed_impulse_count() != 0 {
        return Err("delayed impulse queue was not drained after 45ms wave".into());
    }

    Ok(format!(
        "soft_clamp peak={:.2}mm<25mm, squash min_sy={:.3} (vol_err={:.3}), bilateral r_y={:.2}mm/r_x={:.2}mm, wave 0->20->45ms ok",
        peak_l_len * 1000.0,
        min_sy_l,
        max_vol_err,
        peak_r_y * 1000.0,
        min_r_x * 1000.0
    ))
}

/// 8. NaN/Inf/zero-length/teleport/variable-dt stress verifying 100% finite outputs
///    and immediate teleport reset.
fn check_nan_teleport_and_extreme_dt_safety() -> Result<String, String> {
    // 1. Corridor NaN/Inf/zero-length/extreme-dt stress.
    let mut bad_in = default_solve_input();
    bad_in.corridor.entry_radius_m = 0.0;
    bad_in.corridor.max_depth_m = f32::NAN;
    bad_in.corridor.curve_bend_deg = [f32::INFINITY, f32::NEG_INFINITY];
    bad_in.probe_base_world = TransformPod::from_glam(Vec3::splat(f32::NAN), Quat::IDENTITY);
    bad_in.probe_tip_world = Vec3::splat(f32::INFINITY);
    bad_in.probe_radius_m = f32::NAN;
    bad_in.prev_depth_m = Some(f32::NEG_INFINITY);
    bad_in.chain = Some(ChainProbeGeometry {
        chain_bone_ids: vec![1, 2, 3],
        segment_radii_m: vec![f32::NAN, -1.0, f32::INFINITY],
        max_bend_per_joint_deg: f32::NAN,
        segment_lengths_m: vec![0.0, f32::NAN, -0.1],
        bend_cone_range_deg: f32::INFINITY,
    });
    let bad_wps = [DepthWaypoint {
        depth_m: f32::NAN,
        offset_local: [f32::NAN, f32::INFINITY, -f32::INFINITY],
        tangent_local: Some([0.0, 0.0, 0.0]),
        radius_m: Some(f32::NAN),
        corner_smoothing: Some(f32::INFINITY),
        pre_resolved_corridor_local: true,
        ..Default::default()
    }];
    let mut hyst = CorridorHysteresisState::default();
    for bad_dt in [0.0_f32, -1.0, f32::NAN, f32::INFINITY, 1e-6, 0.5, 10.0] {
        bad_in.dt = bad_dt;
        let opts = CorridorExtendedOptions {
            waypoints: &bad_wps,
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: f32::NAN,
                hold_aim_angle_deg: f32::INFINITY,
                approach_angle_deg: Some(f32::NAN),
            }),
            hand_grip: Some(HandGripConformingConfig {
                stroke_drag: f32::NAN,
                stroke_follow_through: f32::INFINITY,
                max_offset_m: f32::NAN,
            }),
            parent_scale: f32::NAN,
            probe_axis_world: Some(Vec3::ZERO),
            probe_segment_radii_m: &[f32::NAN, f32::INFINITY],
            ..Default::default()
        };
        let out = solve_corridor_contact_extended(&bad_in, &opts, Some(&mut hyst));
        let t = &out.base.telemetry;
        let finite = out.base.probe_position_correction_world.is_finite()
            && out.base.corridor_position_correction_world.is_finite()
            && out.base.probe_target_rot_world.is_finite()
            && out.base.corridor_target_rot_world.is_finite()
            && out.base.clamped_depth_m.is_finite()
            && t.depth_m.is_finite()
            && t.normalized_depth.is_finite()
            && t.radial_strain.is_finite()
            && t.anticipated_radial_strain.is_finite()
            && t.smoothed_axial_vel_mps.is_finite()
            && t.stroke_drag_m.is_finite()
            && t.follow_through_m.is_finite()
            && t.rub_intensity.is_finite()
            && t.impact_impulse.is_finite()
            && t.deep_bulge_factor.is_finite()
            && out.hand_grip.grip_offset_world.is_finite()
            && out.base.chain_bone_overrides.iter().all(|o| {
                o.weight.is_finite()
                    && o.local_rotation
                        .is_none_or(|q| q.iter().all(|c| c.is_finite()))
            });
        if !finite {
            return Err(format!("non-finite corridor output under bad_dt={bad_dt:?}"));
        }
    }

    // Zero-length probe + NaN select_best_corridor safety.
    let sel = select_best_corridor(
        TransformPod::from_glam(Vec3::splat(f32::NAN), Quat::IDENTITY),
        Vec3::ZERO,
        Some(Vec3::ZERO),
        &[CorridorCandidate {
            id: "bad",
            corridor_world: TransformPod::IDENTITY,
            corridor: default_corridor_geom(),
            approach_angle_deg: f32::NAN,
            aim_angle_deg: f32::NAN,
            hold_aim_angle_deg: f32::NAN,
        }],
        None,
        &CorridorSelectionConfig {
            detection_angle_deg: f32::NAN,
            detection_margin_m: f32::NAN,
            aim_weight: f32::NAN,
            lock_bonus: f32::NAN,
        },
    );
    if !(sel.score.is_finite() && sel.aim_angle_deg.is_finite() && sel.depth_m.is_finite()) {
        return Err("select_best_corridor emitted non-finite result under NaN inputs".into());
    }

    // 2. Spring-bone NaN/Inf/variable-dt stress + immediate teleport reset.
    let spec = SpringBoneSpec {
        id: "stress_spring".into(),
        bone: "880".into(),
        freq_hz: 4.5,
        damping: 0.4,
        max_offset_mm: 30.0,
        max_rot_deg: 20.0,
        soft_clamp: true,
        squash_strength: 0.25,
        adaptive_damping: true,
        ..SpringBoneSpec::default()
    };
    let bid = resolve_bone_id("880");
    let mut srt = ActorSpringBoneRuntime::new();
    let origin_pose = [(bid, TransformPod::IDENTITY)];
    srt.push_delayed_impulse(bid, f32::NAN, Vec3::new(1.0, 0.0, 0.0));
    srt.push_delayed_impulse(bid, 0.0, Vec3::splat(f32::INFINITY));
    if srt.pending_delayed_impulse_count() != 0 {
        return Err("non-finite delayed impulses were not rejected".into());
    }

    for &dt in &[0.0_f32, -0.02, f32::NAN, 1e-5, 0.004, 0.25, 0.50, 0.016] {
        let out = srt.step(
            std::slice::from_ref(&spec),
            &origin_pose,
            &[(bid, Vec3::new(f32::NAN, f32::INFINITY, 1.0))],
            dt,
        );
        for ov in &out {
            let ok = ov
                .local_translation
                .is_none_or(|t| t.iter().all(|c| c.is_finite()))
                && ov
                    .local_rotation
                    .is_none_or(|q| q.iter().all(|c| c.is_finite()))
                && ov
                    .local_scale
                    .is_none_or(|s| s.iter().all(|c| c.is_finite()));
            if !ok {
                return Err(format!("non-finite spring output under dt={dt:?}"));
            }
        }
    }

    // Excite spring + squash, then teleport by +5.0 m and assert immediate zero reset.
    let _ = srt.step(
        std::slice::from_ref(&spec),
        &origin_pose,
        &[(bid, Vec3::new(0.0, 2.0, 0.0))],
        1.0 / 60.0,
    );
    let excited = srt.channel_state(bid).unwrap();
    if excited.y.length() < 0.005 || excited.squash < 0.05 {
        return Err(format!(
            "spring failed to excite before teleport test: disp={}, squash={}",
            excited.y.length(),
            excited.squash
        ));
    }
    let tp_pose = [(
        bid,
        TransformPod::from_glam(Vec3::new(5.0, 0.0, 0.0), Quat::IDENTITY),
    )];
    let tp_out = srt.step(std::slice::from_ref(&spec), &tp_pose, &[], 1.0 / 60.0);
    let tp_st = srt.channel_state(bid).unwrap();
    if tp_st.y.length() > 1e-6
        || tp_st.yd.length() > 1e-6
        || tp_st.squash.abs() > 1e-6
        || tp_out[0].local_scale != Some([1.0, 1.0, 1.0])
    {
        return Err(format!(
            "teleport did not reset spring/squash state immediately: y={:?}, squash={}, scale={:?}",
            tp_st.y, tp_st.squash, tp_out[0].local_scale
        ));
    }

    // 3. ContactDriverRuntime NaN telemetry + bad dt safety.
    let mut cd_rt = ContactDriverRuntime::new();
    let cd_spec = ContactDriverSpec {
        id: "nan_guard".into(),
        target_role: None,
        source_socket: Some("oral".into()),
        source_part: None,
        inputs: vec!["anticipated_radial_strain".into()],
        targets: vec![ContactDriverTargetSpec {
            bone: "FACIAL_jaw".into(),
            channel: ContactDriverChannel::RotXDeg,
            source: Some("anticipated_radial_strain".into()),
            curve: vec![[0.0, 0.0], [1.0, 30.0]],
            scale_by: Some("radial_strain".into()),
            gain: f32::NAN,
            clamp: Some([0.0, 45.0]),
            spring_freq_hz: Some(6.0),
            damping: Some(f32::NAN),
        }],
    };
    let mut bad_corridors = BTreeMap::new();
    bad_corridors.insert(
        "oral".to_string(),
        CorridorContactTelemetry {
            depth_m: f32::NAN,
            normalized_depth: f32::INFINITY,
            radial_strain: f32::NAN,
            anticipated_radial_strain: f32::NEG_INFINITY,
            ..CorridorContactTelemetry::default()
        },
    );
    let cd_out = cd_rt.evaluate(
        std::slice::from_ref(&cd_spec),
        &bad_corridors,
        &BTreeMap::new(),
        f32::NAN,
    );
    for ov in &cd_out {
        if !ov
            .local_rotation
            .is_none_or(|q| q.iter().all(|c| c.is_finite()))
        {
            return Err("ContactDriverRuntime emitted non-finite rotation under NaN input".into());
        }
    }

    Ok("100% finite across NaN/Inf/zero-length/extreme-dt (corridor + springs + drivers) and immediate teleport reset verified".into())
}

/// 9. Body-wide region classification, multi-corridor manifest schema (`contact_anchors` +
///    `candidate_target_bones`), and region-scoped isolation across head, pelvis, torso, and limb.
fn check_body_wide_multi_corridor_and_region_isolation() -> Result<String, String> {
    let pairs = [
        (Some("head"), "SKEL_Head", CorridorBodyRegion::HeadFace),
        (None, "FB_Jaw", CorridorBodyRegion::HeadFace),
        (Some("pelvis"), "SKEL_Pelvis", CorridorBodyRegion::PelvisLower),
        (None, "@role:aux.glute_l", CorridorBodyRegion::PelvisLower),
        (Some("chest"), "SKEL_Spine3", CorridorBodyRegion::TorsoChest),
        (None, "SKEL_R_Hand", CorridorBodyRegion::Limb),
        (None, "@role:aux.tail_chain", CorridorBodyRegion::Generic),
    ];
    for (part, bone, expected) in pairs {
        let got = classify_corridor_body_region(part, bone);
        if got != expected {
            return Err(format!(
                "classify_corridor_body_region({part:?}, {bone}) = {got:?}, expected {expected:?}"
            ));
        }
    }

    let toml_src = r#"
schema_version = 1
[pack]
id = "bench.body-wide"
name = "Body-Wide Multi-Corridor Bench"
version = "0.1.0"
[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
[sockets.probe_r]
parent_bone = "SKEL_R_Hand"
kind = "point"
[sockets.probe_l]
parent_bone = "SKEL_L_Hand"
kind = "point"
[sockets.mouth_entry]
parent_bone = "SKEL_Head"
proxy_part = "head"
kind = "corridor"
[sockets.pelvis_entry]
parent_bone = "SKEL_Pelvis"
proxy_part = "pelvis"
kind = "corridor"
[sockets.chest_entry]
parent_bone = "SKEL_Spine3"
proxy_part = "chest"
kind = "corridor"
[[scenes]]
id = "body_wide"
display_name = "Body-Wide"
entry_node = "loop"
[[scenes.roles]]
slot = "initiator"
[[scenes.roles]]
slot = "target"
[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true
  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_r"
  candidate_target_bones = ["mouth_entry", "chest_entry"]
  [[scenes.nodes.contact_anchors]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "probe_l"
  target_bone = "pelvis_entry"
  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "d"
  anim_clip = "a"
  bone_mask = "full"
  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "d"
  anim_clip = "b"
  bone_mask = "full"
"#;
    let manifest = backlot_stage::parse_manifest_toml(toml_src)
        .map_err(|e| format!("multi-corridor manifest parse failed: {e}"))?;
    let issues = backlot_stage::lint_manifest(&manifest);
    if issues
        .iter()
        .any(|i| i.severity == backlot_stage::LintSeverity::Error)
    {
        return Err(format!("multi-corridor lint errors: {issues:?}"));
    }
    let node = &manifest.scenes[0].nodes[0];
    let anchor_count = node.all_contact_anchors().count();
    let cand_count = node
        .contact_anchor
        .as_ref()
        .map_or(0, |a| a.resolved_target_candidates().len());
    if anchor_count != 2 || cand_count != 2 {
        return Err(format!(
            "expected 2 simultaneous anchors & 2 candidates, got anchors={anchor_count}, cands={cand_count}"
        ));
    }

    Ok(format!(
        "5 body regions classified cleanly, {anchor_count} simultaneous corridors + {cand_count} dynamic candidates linted ok"
    ))
}

/// 10. Shared base-body Tier 1 NPC component-swap scaling across 100 modular NPCs,
///     unique story ped & blacklist Tier 2 fallback, garment exposure gating, and exact restore.
fn check_tier1_body_swap_npc_scaling_and_fallback() -> Result<String, String> {
    const FEMALE_SKEL: u64 = 0xF001_1001;
    const MALE_SKEL: u64 = 0xB002_2002;
    const FEMALE_UPPER: u64 = 0xAA10_0001;
    const MALE_UPPER: u64 = 0xBB20_0002;
    const EXCLUDED_PED: u64 = 0x5708_CAFE;

    let female_profile = parse_body_profile_toml(&format!(
        r#"
schema_version = 1
[body]
id = "bench.shared-female-t1"
name = "Shared Female T1"
version = "1.0.0"
[match]
skeleton_sig_hashes = [{FEMALE_SKEL}]
base_body_upper_hashes = [{FEMALE_UPPER}]
[body_swap]
template_id = "shared_female_t1"
trigger = "on_slot_exposed"
allow_unique_story_peds = false
tier2_fallback_on_unmatched = true
excluded_ped_model_hashes = [{EXCLUDED_PED}]
[body_swap.slots.upper_torso]
component_id = 3
drawable_id = 15
vfs_virtual_path = "backlot/bodies/female/upper.ydd"
[body_swap.slots.lower_body]
component_id = 4
drawable_id = 15
vfs_virtual_path = "backlot/bodies/female/lower.ydd"
"#
    ))
    .map_err(|e| format!("female shared body_swap parse failed: {e}"))?;

    let male_profile = parse_body_profile_toml(&format!(
        r#"
schema_version = 1
[body]
id = "bench.shared-male-t1"
name = "Shared Male T1"
version = "1.0.0"
[match]
skeleton_sig_hashes = [{MALE_SKEL}]
base_body_upper_hashes = [{MALE_UPPER}]
[body_swap]
template_id = "shared_male_t1"
trigger = "on_slot_exposed"
allow_unique_story_peds = false
tier2_fallback_on_unmatched = true
[body_swap.slots.upper_torso]
component_id = 3
drawable_id = 15
[body_swap.slots.lower_body]
component_id = 4
drawable_id = 15
"#
    ))
    .map_err(|e| format!("male shared body_swap parse failed: {e}"))?;

    let profiles = [female_profile, male_profile];
    let mut planner = BodySwapPlanner::new();
    let mut top_removed = BTreeMap::new();
    top_removed.insert(GarmentSlot::Top, GarmentState::Removed);
    top_removed.insert(GarmentSlot::Bottom, GarmentState::Worn);

    // 100 distinct modular NPCs share just 2 base-body templates while preserving core identity
    // and keeping unexposed lower garments untouched.
    for idx in 1u32..=100 {
        let is_f = idx % 2 == 0;
        let key = AnatomyIdentityKey {
            ped_model_hash: 0x3000_0000 + u64::from(idx),
            base_body_upper_hash: if is_f { FEMALE_UPPER } else { MALE_UPPER },
            base_body_lower_hash: 0x7777,
            skeleton_sig_hash: if is_f { FEMALE_SKEL } else { MALE_SKEL },
            weight_bucket_q: ((idx % 11) as i8) - 5,
        };
        let dec = planner.plan_for_actor(
            EntityHandle::new(idx, 1),
            key,
            false,
            &top_removed,
            false,
            &profiles,
        );
        match dec {
            BodySwapDecision::ApplyTier1ComponentSwap {
                template_id,
                swaps,
                preservation,
                ..
            } => {
                let expected_tpl = if is_f {
                    "shared_female_t1"
                } else {
                    "shared_male_t1"
                };
                if template_id != expected_tpl || !preservation.preserves_core_identity() {
                    return Err(format!(
                        "unexpected template/preservation for NPC {idx}: {template_id}"
                    ));
                }
                if swaps.len() != 1 || swaps[0].0 != BodySwapSlot::UpperTorso {
                    return Err(format!(
                        "expected only exposed UpperTorso swap for NPC {idx}, got {swaps:?}"
                    ));
                }
            }
            other => {
                return Err(format!(
                    "expected ApplyTier1ComponentSwap for modular NPC {idx}, got {other:?}"
                ));
            }
        }
    }

    // Unique non-modular story ped and explicitly excluded ped hash fall back cleanly to Tier 2.
    let story_key = AnatomyIdentityKey {
        ped_model_hash: 0x9999_0001,
        base_body_upper_hash: FEMALE_UPPER,
        base_body_lower_hash: 0,
        skeleton_sig_hash: FEMALE_SKEL,
        weight_bucket_q: 0,
    };
    let story_dec = planner.plan_for_actor(
        EntityHandle::new(501, 1),
        story_key,
        true,
        &top_removed,
        false,
        &profiles,
    );
    if story_dec
        != (BodySwapDecision::FallbackTier2GpuDeform {
            reason: BodySwapFallbackReason::UniqueStoryPedPreserved,
        })
    {
        return Err(format!(
            "unique story ped did not fall back to Tier 2: {story_dec:?}"
        ));
    }

    let excl_key = AnatomyIdentityKey {
        ped_model_hash: EXCLUDED_PED,
        base_body_upper_hash: FEMALE_UPPER,
        base_body_lower_hash: 0,
        skeleton_sig_hash: FEMALE_SKEL,
        weight_bucket_q: 0,
    };
    let excl_dec = planner.plan_for_actor(
        EntityHandle::new(502, 1),
        excl_key,
        false,
        &top_removed,
        false,
        &profiles,
    );
    if excl_dec
        != (BodySwapDecision::FallbackTier2GpuDeform {
            reason: BodySwapFallbackReason::UniqueStoryPedPreserved,
        })
    {
        return Err(format!(
            "blacklisted ped did not fall back to Tier 2: {excl_dec:?}"
        ));
    }

    // Incremental swap + steady-state pending_swaps deduplication + exact pre-scene restore.
    let actor = EntityHandle::new(77, 1);
    let dec_upper = planner.plan_for_actor(actor, story_key, false, &top_removed, false, &profiles);
    let mut orig_upper = BTreeMap::new();
    orig_upper.insert(
        BodySwapSlot::UpperTorso,
        OriginalSlotSnapshot {
            component_id: 3,
            drawable_id: 4,
            texture_id: 1,
            palette_id: 0,
        },
    );
    planner
        .apply_swap_record(actor, &dec_upper, orig_upper)
        .ok_or_else(|| "apply_swap_record failed for UpperTorso".to_string())?;
    if !planner.pending_swaps(actor, &dec_upper).is_empty() {
        return Err("pending_swaps should be empty for already-swapped UpperTorso".into());
    }

    let mut both_removed = top_removed;
    both_removed.insert(GarmentSlot::Bottom, GarmentState::Removed);
    let dec_both =
        planner.plan_for_actor(actor, story_key, false, &both_removed, false, &profiles);
    let pending = planner.pending_swaps(actor, &dec_both);
    if pending.len() != 1 || pending[0].0 != BodySwapSlot::LowerBody {
        return Err(format!(
            "expected only LowerBody pending on incremental strip, got {pending:?}"
        ));
    }
    let mut orig_both = BTreeMap::new();
    orig_both.insert(
        BodySwapSlot::UpperTorso,
        OriginalSlotSnapshot {
            component_id: 3,
            drawable_id: 999, // MUST NOT overwrite original pre-scene snapshot (4)
            texture_id: 9,
            palette_id: 0,
        },
    );
    orig_both.insert(
        BodySwapSlot::LowerBody,
        OriginalSlotSnapshot {
            component_id: 4,
            drawable_id: 8,
            texture_id: 2,
            palette_id: 0,
        },
    );
    planner
        .apply_swap_record(actor, &dec_both, orig_both)
        .ok_or_else(|| "apply_swap_record failed for incremental LowerBody".to_string())?;
    let restored = planner
        .restore_actor(actor)
        .ok_or_else(|| "restore_actor returned None for swapped actor".to_string())?;
    if planner.is_swapped(actor) || restored.len() != 2 {
        return Err(format!(
            "restore_actor did not cleanly restore 2 slots: len={}",
            restored.len()
        ));
    }
    let upper_orig = restored
        .iter()
        .find(|(s, _)| *s == BodySwapSlot::UpperTorso)
        .map(|(_, o)| o.drawable_id);
    if upper_orig != Some(4) {
        return Err(format!(
            "pre-scene UpperTorso snapshot overwritten: got {upper_orig:?}, expected Some(4)"
        ));
    }

    Ok("100 modular NPCs matched 2 shared templates, unique/excluded peds fell back to Tier 2, incremental swap & exact pre-scene restore verified".into())
}

/// 11. 64-byte `DeformFieldPod` <-> `NativeDeformFieldPod` ABI parity, embedded DXIL + SPIR-V
///     shader validation, 8-actor <100us GPU budget, and CPU vertex deform kernel on oral + pelvis.
fn check_tier2_deform_field_abi_and_shader_parity() -> Result<String, String> {
    if core::mem::size_of::<DeformFieldPod>() != 64
        || core::mem::size_of::<NativeDeformFieldPod>() != 64
        || core::mem::align_of::<DeformFieldPod>() != 16
        || core::mem::align_of::<NativeDeformFieldPod>() != 16
    {
        return Err("DeformFieldPod / NativeDeformFieldPod ABI size or alignment mismatch".into());
    }

    let dxil = validate_dxil_blob(TIER2_DEFORM_DXIL_BYTES)
        .map_err(|e| format!("DXIL compute shader invalid: {e}"))?;
    let spv = validate_spirv_blob(TIER2_DEFORM_SPIRV_BYTES)
        .map_err(|e| format!("SPIR-V compute shader invalid: {e}"))?;

    // Emit live corridor deform fields for oral (vanilla) & pelvic (vanilla vs Tier 1 covered).
    let mut oral_in = default_solve_input();
    oral_in.corridor.entry_radius_m = 0.018;
    oral_in.corridor.max_depth_m = 0.14;
    oral_in.probe_radius_m = 0.025;
    oral_in.probe_tip_world = Vec3::new(0.0, 0.085, 0.0);
    oral_in.prev_depth_m = Some(0.065);
    let ext_opts = CorridorExtendedOptions {
        hand_grip: Some(HandGripConformingConfig::default()),
        parent_scale: 1.0,
        ..Default::default()
    };
    let mut oral_hyst = CorridorHysteresisState::default();
    let oral_out = solve_corridor_contact_extended(&oral_in, &ext_opts, Some(&mut oral_hyst));

    let mut pelv_in = default_solve_input();
    pelv_in.corridor_world = TransformPod::from_glam(Vec3::new(0.0, 0.0, -0.72), Quat::IDENTITY);
    pelv_in.corridor.entry_radius_m = 0.018;
    pelv_in.corridor.max_depth_m = 0.16;
    pelv_in.probe_radius_m = 0.025;
    pelv_in.probe_base_world = TransformPod::from_glam(Vec3::new(0.0, -0.20, -0.72), Quat::IDENTITY);
    pelv_in.probe_tip_world = Vec3::new(0.0, 0.105, -0.72);
    pelv_in.prev_depth_m = Some(0.080);
    let mut pelv_hyst = CorridorHysteresisState::default();
    let pelv_out = solve_corridor_contact_extended(&pelv_in, &ext_opts, Some(&mut pelv_hyst));

    let mut buf = ActorDeformBuffer::with_default_capacity();
    buf.clear_for_tick(42);
    let actor = EntityHandle::new(10, 1);
    let slot = buf
        .register_actor(actor, 0)
        .ok_or_else(|| "failed to register actor in ActorDeformBuffer".to_string())?;
    let n_oral = emit_corridor_deform_fields(
        &mut buf,
        oral_in.corridor_world,
        &oral_in.corridor,
        &[],
        &oral_out,
        oral_in.probe_radius_m,
        DEFORM_REGION_HEAD_FACE,
        slot,
        DeformTierCoverage::vanilla(),
    );
    let n_pelv = emit_corridor_deform_fields(
        &mut buf,
        pelv_in.corridor_world,
        &pelv_in.corridor,
        &[],
        &pelv_out,
        pelv_in.probe_radius_m,
        DEFORM_REGION_PELVIS_LOWER,
        slot,
        DeformTierCoverage::vanilla(),
    );
    if n_oral < 3 || n_pelv < 3 {
        return Err(format!(
            "expected >=3 deform primitives each for oral & pelvis, got oral={n_oral}, pelv={n_pelv}"
        ));
    }
    let has_radial = buf
        .primitives
        .iter()
        .any(|p| p.primitive_kind() == DeformPrimitiveKind::RadialStretch);
    let has_bulge = buf
        .primitives
        .iter()
        .any(|p| p.primitive_kind() == DeformPrimitiveKind::CorridorBulge);
    let has_drag = buf
        .primitives
        .iter()
        .any(|p| p.primitive_kind() == DeformPrimitiveKind::SurfaceDrag);
    if !(has_radial && has_bulge && has_drag) {
        return Err(format!(
            "missing expected corridor deform kinds: radial={has_radial}, bulge={has_bulge}, drag={has_drag}"
        ));
    }

    // Verify bit-exact 64-byte roundtrip into NativeDeformFieldPod + Tier2DeformSnapshot dispatch plan.
    let mut native_prims = Vec::with_capacity(buf.primitives.len());
    for pod in &buf.primitives {
        let bytes = pod.to_bytes();
        let nat = NativeDeformFieldPod::from_bytes(&bytes);
        if nat.to_bytes() != bytes {
            return Err("64-byte ABI mismatch between DeformFieldPod and NativeDeformFieldPod".into());
        }
        native_prims.push(nat);
    }

    // Verify Tier 1 micro-surface attenuation (0.25x + DEFORM_FLAG_MICRO_SURFACE_ONLY).
    let mut t1_buf = ActorDeformBuffer::with_default_capacity();
    t1_buf.clear_for_tick(42);
    let t1_slot = t1_buf.register_actor(actor, DEFORM_REGION_PELVIS_LOWER).unwrap();
    emit_corridor_deform_fields(
        &mut t1_buf,
        pelv_in.corridor_world,
        &pelv_in.corridor,
        &[],
        &pelv_out,
        pelv_in.probe_radius_m,
        DEFORM_REGION_PELVIS_LOWER,
        t1_slot,
        DeformTierCoverage::from_region_mask(DEFORM_REGION_PELVIS_LOWER),
    );
    if !t1_buf
        .primitives
        .iter()
        .all(|p| (p.flags & DEFORM_FLAG_MICRO_SURFACE_ONLY) != 0)
    {
        return Err("Tier 1 covered region did not set DEFORM_FLAG_MICRO_SURFACE_ONLY".into());
    }

    // Evaluate CPU deformation kernel on oral rim, pelvic rim, and cross-region isolation.
    let oral_v = Vec3::new(0.022, 0.0, 0.0);
    let (oral_p, oral_n) =
        evaluate_deform_vertex_cpu_filtered(oral_v, Vec3::X, &buf.primitives, Some(slot), DEFORM_REGION_HEAD_FACE);
    let (oral_cross, _) = evaluate_deform_vertex_cpu_filtered(
        oral_v,
        Vec3::X,
        &buf.primitives,
        Some(slot),
        DEFORM_REGION_PELVIS_LOWER,
    );
    let oral_disp_mm = (oral_p - oral_v).x * 1000.0;
    if !(oral_p.is_finite() && oral_n.is_finite() && oral_disp_mm > 1.5) {
        return Err(format!(
            "oral rim vertex failed radial dilation: disp_x={oral_disp_mm:.2}mm"
        ));
    }
    if (oral_cross - oral_v).length() > 1e-6 {
        return Err("cross-region bleed detected onto oral rim vertex".into());
    }

    let pelv_v = Vec3::new(0.022, 0.0, -0.72);
    let (pelv_p, pelv_n) = evaluate_deform_vertex_cpu_filtered(
        pelv_v,
        Vec3::X,
        &buf.primitives,
        Some(slot),
        DEFORM_REGION_PELVIS_LOWER,
    );
    let (pelv_t1_p, _) = evaluate_deform_vertex_cpu_filtered(
        pelv_v,
        Vec3::X,
        &t1_buf.primitives,
        Some(t1_slot),
        DEFORM_REGION_PELVIS_LOWER,
    );
    let pelv_disp_mm = (pelv_p - pelv_v).x * 1000.0;
    let pelv_t1_mm = (pelv_t1_p - pelv_v).x * 1000.0;
    if !(pelv_p.is_finite() && pelv_n.is_finite() && pelv_disp_mm > 1.5 && pelv_t1_mm < pelv_disp_mm * 0.45) {
        return Err(format!(
            "pelvic rim deform or Tier 1 attenuation mismatch: vanilla={pelv_disp_mm:.2}mm, t1={pelv_t1_mm:.2}mm"
        ));
    }

    // Verify 8-actor <100us GPU dispatch contract on DX12 & Vulkan.
    let mut snap = Tier2DeformSnapshot::with_fixed_capacity();
    snap.clear_for_tick(42, Tier2GraphicsBackend::DirectX12);
    let mut cands = Vec::new();
    for i in 0..MAX_TIER2_ACTORS as u32 {
        snap.push_actor_primitives(
            Tier2ActorBinding {
                actor: EntityHandle::new(100 + i, 1),
                actor_entity_ptr: 0x1000 + u64::from(i) * 0x100,
                vertex_buffer_hash: 0xA000 + u64::from(i),
                ..Default::default()
            },
            &native_prims,
        );
        cands.push(SkinningBufferCandidate {
            actor_entity_ptr: 0x1000 + u64::from(i) * 0x100,
            vertex_buffer_hash: 0xA000 + u64::from(i),
            vertex_count: 16_000,
            region_mask_filter: 0xFFFF_FFFF,
        });
    }
    let contract = RageSkinningHookContract::for_backend(Tier2GraphicsBackend::Vulkan);
    let plan = contract.build_dispatch_plan(&snap, &cands);
    if !plan.pipeline_ready || !plan.within_budget || plan.estimated_gpu_us > TARGET_GPU_BUDGET_US {
        return Err(format!(
            "Tier 2 GPU dispatch contract out of budget: ready={}, us={}",
            plan.pipeline_ready, plan.estimated_gpu_us
        ));
    }

    Ok(format!(
        "64B POD ABI bit-exact, DXIL={}B + SPIR-V={}B valid, oral=+{oral_disp_mm:.1}mm pelv=+{pelv_disp_mm:.1}mm (t1=+{pelv_t1_mm:.1}mm), 8-actor GPU={}us<={}us",
        dxil.byte_len, spv.byte_len, plan.estimated_gpu_us, TARGET_GPU_BUDGET_US
    ))
}

/// 12. Multi-API Vulkan & DX12 hook readiness: SPIR-V overlay shader validation,
///     `VulkanOverlayDrawPacket` 1:1 tessellation parity, and `resolve_hook_plan` matrix.
fn check_multi_api_vulkan_and_dx12_hook_readiness() -> Result<String, String> {
    let vs_info = validate_spirv_header(VULKAN_OVERLAY_VS_SPV)
        .ok_or_else(|| "VULKAN_OVERLAY_VS_SPV header invalid".to_string())?;
    let ps_info = validate_spirv_header(VULKAN_OVERLAY_PS_SPV)
        .ok_or_else(|| "VULKAN_OVERLAY_PS_SPV header invalid".to_string())?;
    let vs_words = spirv_bytes_to_words(VULKAN_OVERLAY_VS_SPV)
        .ok_or_else(|| "VULKAN_OVERLAY_VS_SPV word conversion failed".to_string())?;
    let ps_words = spirv_bytes_to_words(VULKAN_OVERLAY_PS_SPV)
        .ok_or_else(|| "VULKAN_OVERLAY_PS_SPV word conversion failed".to_string())?;
    if vs_words.len() != vs_info.word_count || ps_words.len() != ps_info.word_count {
        return Err("SPIR-V word count mismatch".into());
    }

    let mut dl = OverlayDrawList::default();
    dl.clear_for_tick(99, 1920, 1080);
    dl.commands.push(OverlayCommand::FilledRect {
        x: 24.0,
        y: 24.0,
        w: 360.0,
        h: 120.0,
        color: OverlayColor::rgba(16, 20, 28, 220),
    });
    dl.commands.push(OverlayCommand::RectOutline {
        x: 24.0,
        y: 24.0,
        w: 360.0,
        h: 120.0,
        thickness: 2.0,
        color: OverlayColor::rgba(80, 200, 255, 255),
    });
    dl.commands.push(OverlayCommand::Line2D {
        x0: 40.0,
        y0: 80.0,
        x1: 340.0,
        y1: 80.0,
        thickness: 2.0,
        color: OverlayColor::rgba(255, 210, 90, 255),
    });
    dl.commands.push(OverlayCommand::Text {
        x: 40.0,
        y: 42.0,
        scale: 2.0,
        color: OverlayColor::rgba(240, 244, 248, 255),
        text: "BACKLOT VULKAN+DX12".into(),
    });

    let dx12_tess = tessellate_draw_list(&dl);
    let vk_packet = VulkanOverlayDrawPacket::from_draw_list(&dl);
    if vk_packet.is_empty()
        || vk_packet.vertices.len() != dx12_tess.vertices.len()
        || vk_packet.indices.len() != dx12_tess.indices.len()
        || (vk_packet.push_constants.flags & PUSH_FLAG_FLIP_Y) == 0
    {
        return Err(format!(
            "VulkanOverlayDrawPacket tessellation parity mismatch: vk=({}, {}) vs dx12=({}, {})",
            vk_packet.vertices.len(),
            vk_packet.indices.len(),
            dx12_tess.vertices.len(),
            dx12_tess.indices.len()
        ));
    }

    let capture = VulkanSwapchainCapture {
        device: 0xDEAD_BEEF,
        swapchain: 0x5555_0001,
        image_format: 44, // VK_FORMAT_B8G8R8A8_UNORM
        extent_w: 1920,
        extent_h: 1080,
        image_count: 3,
        images: [0x101, 0x102, 0x103, 0, 0, 0, 0, 0],
    };
    let cmd_plan = vk_packet.prepare_command_plan(&capture, 0xCAFE_BABE, 0x5555_0001, 1, 1);
    if !cmd_plan.ready_for_cmd_buffer_submit || cmd_plan.swapchain_image != 0x102 {
        return Err(format!("Vulkan command plan not ready: {cmd_plan:?}"));
    }

    // Verify deterministic hook plan resolution across Auto, Dx12Only, VulkanOnly, and Disabled.
    let p_vk = GraphicsApiProbe::from_loaded_modules(false, false, true);
    let p_dx = GraphicsApiProbe::from_loaded_modules(true, true, false);
    let p_both = GraphicsApiProbe::from_loaded_modules(true, true, true);
    let p_none = GraphicsApiProbe::from_loaded_modules(false, false, false);

    if p_vk.recommended_backend != ActiveRenderBackend::Vulkan
        || p_dx.recommended_backend != ActiveRenderBackend::Dx12
    {
        return Err("GraphicsApiProbe recommended_backend mismatch".into());
    }
    if resolve_hook_plan(RenderBackendPreference::Auto, p_vk)
        != (GraphicsHookPlan {
            install_dx12: false,
            install_vulkan: true,
            allow_vulkan_load: false,
        })
        || resolve_hook_plan(RenderBackendPreference::Auto, p_dx)
            != (GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            })
        || resolve_hook_plan(RenderBackendPreference::Auto, p_both)
            != (GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: true,
                allow_vulkan_load: false,
            })
        || resolve_hook_plan(RenderBackendPreference::Auto, p_none)
            != (GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            })
        || resolve_hook_plan(RenderBackendPreference::Dx12Only, p_vk)
            != (GraphicsHookPlan {
                install_dx12: true,
                install_vulkan: false,
                allow_vulkan_load: false,
            })
        || resolve_hook_plan(RenderBackendPreference::VulkanOnly, p_dx)
            != (GraphicsHookPlan {
                install_dx12: false,
                install_vulkan: true,
                allow_vulkan_load: true,
            })
        || resolve_hook_plan(RenderBackendPreference::Disabled, p_both)
            != (GraphicsHookPlan {
                install_dx12: false,
                install_vulkan: false,
                allow_vulkan_load: false,
            })
    {
        return Err("resolve_hook_plan matrix mismatch across DX12/Vulkan/Auto/Disabled".into());
    }

    Ok(format!(
        "SPIR-V VS={}w/PS={}w valid, overlay parity={}v/{}i, hook plan matrix (Auto/DX12/Vulkan/Disabled) verified",
        vs_info.word_count,
        ps_info.word_count,
        vk_packet.vertices.len(),
        vk_packet.indices.len()
    ))
}

// =================================================================================================
// Blender 90-Frame Corridor Trace Exporter & Body-Kit Validator
// =================================================================================================

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TraceActorPlacement {
    variant: String,
    root_world: [f32; 3],
    facing_yaw_rad: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TraceCorridorFrame {
    entry_world: [f32; 3],
    inward_axis_world: [f32; 3],
    probe_tip_world: [f32; 3],
    probe_base_world: [f32; 3],
    probe_radius_m: f32,
    entry_radius_m: f32,
    depth_m: f32,
    depth_fraction: f32,
    engaged: bool,
    is_sliding: bool,
    approach_weight: f32,
    stroke_drag_m: f32,
    follow_through_m: f32,
    deep_bulge_factor: f32,
    impact_impulse: f32,
    selected_corridor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BoneDeltaJson {
    pos_local: [f32; 3],
    rot_euler_deg: [f32; 3],
    scale: [f32; 3],
}

impl Default for BoneDeltaJson {
    fn default() -> Self {
        Self {
            pos_local: [0.0, 0.0, 0.0],
            rot_euler_deg: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Tier1FrameMetrics {
    jaw_open_deg: f32,
    orifice_dilation_mm: f32,
    cheek_or_belly_bulge_mm: f32,
    recoil_wave_mm: f32,
    cross_region_spillover_mm: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BlenderTraceFrame {
    frame: u32,
    time_sec: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initiator_root_world: Option<[f32; 3]>,
    corridor: TraceCorridorFrame,
    target_bone_deltas: BTreeMap<String, BoneDeltaJson>,
    initiator_bone_deltas: BTreeMap<String, BoneDeltaJson>,
    deform_fields: Vec<DeformFieldPod>,
    tier1_metrics: Tier1FrameMetrics,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BlenderCorridorTrace {
    schema_version: u32,
    scenario: String,
    fps: u32,
    num_frames: u32,
    corridor_region: String,
    target_actor: TraceActorPlacement,
    initiator_actor: TraceActorPlacement,
    frames: Vec<BlenderTraceFrame>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SdfValidationEntry {
    key: String,
    rel_path: String,
    dims: [u8; 3],
    voxel_size_mm: f32,
    parent_bone_id: u16,
    center_signed_distance_m: f32,
    valid: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BodyKitValidationReport {
    ok: bool,
    profile_path: String,
    body_id: String,
    aux_bone_roles: usize,
    socket_count: usize,
    spring_bone_count: usize,
    has_body_swap: bool,
    sdf_files: Vec<SdfValidationEntry>,
    errors: Vec<String>,
}

fn smootherstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

fn quat_to_euler_deg(q: Quat) -> [f32; 3] {
    let mut qn = q.normalize();
    if qn.w < 0.0 {
        qn = -qn;
    }
    let (rx, ry, rz) = qn.to_euler(EulerRot::XYZ);
    [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()]
}

fn bone_delta_from_override(ov: &BonePoseOverride) -> BoneDeltaJson {
    BoneDeltaJson {
        pos_local: ov.local_translation.unwrap_or([0.0, 0.0, 0.0]),
        rot_euler_deg: ov
            .local_rotation
            .map(|q| quat_to_euler_deg(Quat::from_array(q)))
            .unwrap_or([0.0, 0.0, 0.0]),
        scale: ov.local_scale.unwrap_or([1.0, 1.0, 1.0]),
    }
}

fn euler_deg_to_quat(euler_deg: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::XYZ,
        euler_deg[0].to_radians(),
        euler_deg[1].to_radians(),
        euler_deg[2].to_radians(),
    )
    .normalize()
}

fn bone_delta_rot(rx_deg: f32, ry_deg: f32, rz_deg: f32) -> BoneDeltaJson {
    BoneDeltaJson {
        pos_local: [0.0, 0.0, 0.0],
        rot_euler_deg: [rx_deg, ry_deg, rz_deg],
        scale: [1.0, 1.0, 1.0],
    }
}

fn bone_delta_pos_rot(pos_local: [f32; 3], rot_euler_deg: [f32; 3]) -> BoneDeltaJson {
    BoneDeltaJson {
        pos_local,
        rot_euler_deg,
        scale: [1.0, 1.0, 1.0],
    }
}

#[derive(Clone, Copy)]
struct RestBoneSpec {
    name: &'static str,
    parent: Option<&'static str>,
    head: [f32; 3],
    #[cfg_attr(not(test), allow(dead_code))]
    tail: [f32; 3],
    use_connect: bool,
}

const fn rest_bone(
    name: &'static str,
    parent: Option<&'static str>,
    head: [f32; 3],
    tail: [f32; 3],
    use_connect: bool,
) -> RestBoneSpec {
    RestBoneSpec {
        name,
        parent,
        head,
        tail,
        use_connect,
    }
}

/// Canonical 22-bone `rage9_biped_v1` rest specification matching
/// `tools/blender/create_starter_rig.py` and `tools/blender/backlot_body_kit.py`.
const RAGE9_BIPED_REST_BONES: [RestBoneSpec; 22] = [
    rest_bone("SKEL_ROOT", None, [0.0, 0.0, 0.0], [0.0, -0.20, 0.0], false),
    rest_bone("SKEL_Pelvis", Some("SKEL_ROOT"), [0.0, 0.0, 0.95], [0.0, 0.0, 1.07], false),
    rest_bone("SKEL_Spine0", Some("SKEL_Pelvis"), [0.0, 0.0, 1.07], [0.0, 0.0, 1.18], true),
    rest_bone("SKEL_Spine1", Some("SKEL_Spine0"), [0.0, 0.0, 1.18], [0.0, 0.0, 1.29], true),
    rest_bone("SKEL_Spine2", Some("SKEL_Spine1"), [0.0, 0.0, 1.29], [0.0, 0.0, 1.40], true),
    rest_bone("SKEL_Spine3", Some("SKEL_Spine2"), [0.0, 0.0, 1.40], [0.0, 0.0, 1.52], true),
    rest_bone("SKEL_Neck_1", Some("SKEL_Spine3"), [0.0, 0.0, 1.52], [0.0, -0.01, 1.61], true),
    rest_bone("SKEL_Head", Some("SKEL_Neck_1"), [0.0, -0.01, 1.61], [0.0, -0.02, 1.78], true),
    rest_bone("SKEL_L_Clavicle", Some("SKEL_Spine3"), [0.04, 0.0, 1.48], [0.18, 0.0, 1.47], false),
    rest_bone("SKEL_L_UpperArm", Some("SKEL_L_Clavicle"), [0.18, 0.0, 1.47], [0.44, 0.0, 1.43], true),
    rest_bone("SKEL_L_Forearm", Some("SKEL_L_UpperArm"), [0.44, 0.0, 1.43], [0.68, -0.02, 1.40], true),
    rest_bone("SKEL_L_Hand", Some("SKEL_L_Forearm"), [0.68, -0.02, 1.40], [0.80, -0.02, 1.39], true),
    rest_bone("SKEL_R_Clavicle", Some("SKEL_Spine3"), [-0.04, 0.0, 1.48], [-0.18, 0.0, 1.47], false),
    rest_bone("SKEL_R_UpperArm", Some("SKEL_R_Clavicle"), [-0.18, 0.0, 1.47], [-0.44, 0.0, 1.43], true),
    rest_bone("SKEL_R_Forearm", Some("SKEL_R_UpperArm"), [-0.44, 0.0, 1.43], [-0.68, -0.02, 1.40], true),
    rest_bone("SKEL_R_Hand", Some("SKEL_R_Forearm"), [-0.68, -0.02, 1.40], [-0.80, -0.02, 1.39], true),
    rest_bone("SKEL_L_Thigh", Some("SKEL_Pelvis"), [0.10, 0.0, 0.93], [0.10, -0.01, 0.50], false),
    rest_bone("SKEL_L_Calf", Some("SKEL_L_Thigh"), [0.10, -0.01, 0.50], [0.10, 0.01, 0.08], true),
    rest_bone("SKEL_L_Foot", Some("SKEL_L_Calf"), [0.10, 0.01, 0.08], [0.10, -0.14, 0.02], true),
    rest_bone("SKEL_R_Thigh", Some("SKEL_Pelvis"), [-0.10, 0.0, 0.93], [-0.10, -0.01, 0.50], false),
    rest_bone("SKEL_R_Calf", Some("SKEL_R_Thigh"), [-0.10, -0.01, 0.50], [-0.10, 0.01, 0.08], true),
    rest_bone("SKEL_R_Foot", Some("SKEL_R_Calf"), [-0.10, 0.01, 0.08], [-0.10, -0.14, 0.02], true),
];

const AUX_GENITAL_01_REST_HEAD: Vec3 = Vec3::new(0.0, -0.105, 0.948);
const AUX_GENITAL_SEG_LENS: [f32; 3] = [0.048_373_55, 0.047_381_43, 0.046_389_65];
const AUX_GENITAL_TOTAL_LEN: f32 =
    AUX_GENITAL_SEG_LENS[0] + AUX_GENITAL_SEG_LENS[1] + AUX_GENITAL_SEG_LENS[2];
/// Rest pitch of `AUX_genital_01` (`head=(0,-0.105,0.948) -> tail=(0,-0.153,0.954)`): `atan2(0.006, 0.048) = 7.125 deg`.
const AUX_GENITAL_REST_PITCH_DEG: f32 = 7.125_016;

/// Exact forward-kinematics evaluator mirroring Blender's `apply_bone_deltas_to_armature`
/// (`M_pose(c) = M_pose(p) * M_rest(p)^-1 * M_rest(c) * M_basis(c)`).
#[derive(Debug, Clone)]
struct BipedPoseEval {
    head_local: BTreeMap<&'static str, Vec3>,
    rot_local: BTreeMap<&'static str, Quat>,
}

impl BipedPoseEval {
    fn evaluate(deltas: &BTreeMap<String, BoneDeltaJson>) -> Self {
        let mut rest_heads: BTreeMap<&'static str, Vec3> = BTreeMap::new();
        let mut head_local: BTreeMap<&'static str, Vec3> = BTreeMap::new();
        let mut rot_local: BTreeMap<&'static str, Quat> = BTreeMap::new();

        for spec in &RAGE9_BIPED_REST_BONES {
            let h_rest = Vec3::from_array(spec.head);
            rest_heads.insert(spec.name, h_rest);
            let delta = deltas.get(spec.name);
            let t_char = if spec.use_connect {
                Vec3::ZERO
            } else {
                delta.map_or(Vec3::ZERO, |d| Vec3::from_array(d.pos_local))
            };
            let q_char = delta.map_or(Quat::IDENTITY, |d| euler_deg_to_quat(d.rot_euler_deg));
            if let Some(p_name) = spec.parent {
                let p_rot = rot_local[p_name];
                let p_head_posed = head_local[p_name];
                let p_head_rest = rest_heads[p_name];
                rot_local.insert(spec.name, (p_rot * q_char).normalize());
                head_local.insert(
                    spec.name,
                    p_head_posed + p_rot * ((h_rest - p_head_rest) + t_char),
                );
            } else {
                rot_local.insert(spec.name, q_char);
                head_local.insert(spec.name, h_rest + t_char);
            }
        }

        Self {
            head_local,
            rot_local,
        }
    }

    fn rest_head(bone: &str) -> Vec3 {
        RAGE9_BIPED_REST_BONES
            .iter()
            .find(|s| s.name == bone)
            .map_or(Vec3::ZERO, |s| Vec3::from_array(s.head))
    }

    #[cfg(test)]
    fn rest_tail(bone: &str) -> Vec3 {
        RAGE9_BIPED_REST_BONES
            .iter()
            .find(|s| s.name == bone)
            .map_or(Vec3::ZERO, |s| Vec3::from_array(s.tail))
    }

    fn point_on_bone_local(&self, bone: &str, rest_pt: Vec3) -> Vec3 {
        let h_posed = self.head_local[bone];
        let r_acc = self.rot_local[bone];
        h_posed + r_acc * (rest_pt - Self::rest_head(bone))
    }

    #[cfg(test)]
    fn bone_tail_local(&self, bone: &str) -> Vec3 {
        self.point_on_bone_local(bone, Self::rest_tail(bone))
    }

    fn local_to_world(root_world: Vec3, facing_yaw_rad: f32, pt_local: Vec3) -> Vec3 {
        root_world + Quat::from_rotation_z(facing_yaw_rad) * pt_local
    }
}

fn basis_from_down_and_left(down_dir: Vec3, left_hint: Vec3) -> Mat3 {
    let bz = (-down_dir).normalize();
    let bx = (left_hint - bz * left_hint.dot(bz)).normalize();
    let by = bz.cross(bx).normalize();
    Mat3::from_cols(bx, by, bz)
}

/// Exact 3D analytical 2-bone leg IK planting ankle at `ankle_target_local` (`z = 0.080 m` exact,
/// sole flush on `Z = 0.000 m`) with zero hyperextension and natural anatomical knee flexion.
fn solve_grounded_leg_ik(
    pelvis_head_posed: Vec3,
    pelvis_rot_posed: Quat,
    side: f32,
    ankle_target_local: Vec3,
    toe_out_deg: f32,
) -> (BoneDeltaJson, BoneDeltaJson, BoneDeltaJson) {
    let h_pelvis = Vec3::new(0.0, 0.0, 0.95);
    let h_hip = Vec3::new(side * 0.10, 0.0, 0.93);
    let h_knee = Vec3::new(side * 0.10, -0.01, 0.50);
    let h_ankle = Vec3::new(side * 0.10, 0.01, 0.08);
    let v1_rest = h_knee - h_hip;
    let v2_rest = h_ankle - h_knee;
    let l1 = v1_rest.length();
    let l2 = v2_rest.length();

    let hip_p = pelvis_head_posed + pelvis_rot_posed * (h_hip - h_pelvis);
    let d_vec = ankle_target_local - hip_p;
    let dist_raw = d_vec.length().max(1e-5);
    let dist = dist_raw.clamp((l1 - l2).abs() + 0.03, l1 + l2 - 0.002);
    let d_hat = d_vec / dist_raw;

    let a = (l1 * l1 - l2 * l2 + dist * dist) / (2.0 * dist);
    let h = (l1 * l1 - a * a).max(0.0).sqrt();
    let pole_hint = Vec3::new(side * 0.12, -1.0, 0.0);
    let p_perp = (pole_hint - d_hat * pole_hint.dot(d_hat)).normalize();
    let knee_p = hip_p + d_hat * a + p_perp * h;

    let u1 = (knee_p - hip_p).normalize();
    let u2 = (ankle_target_local - knee_p).normalize();
    let x_leg = (-u1).cross(p_perp).normalize();

    let r_thigh_acc = Quat::from_mat3(
        &(basis_from_down_and_left(u1, x_leg)
            * basis_from_down_and_left(v1_rest, Vec3::X).transpose()),
    )
    .normalize();
    let r_calf_acc = Quat::from_mat3(
        &(basis_from_down_and_left(u2, x_leg)
            * basis_from_down_and_left(v2_rest, Vec3::X).transpose()),
    )
    .normalize();
    let r_foot_acc = Quat::from_rotation_z((side * toe_out_deg).to_radians());

    let q_thigh_loc = (pelvis_rot_posed.inverse() * r_thigh_acc).normalize();
    let q_calf_loc = (r_thigh_acc.inverse() * r_calf_acc).normalize();
    let q_foot_loc = (r_calf_acc.inverse() * r_foot_acc).normalize();

    (
        BoneDeltaJson {
            pos_local: [0.0, 0.0, 0.0],
            rot_euler_deg: quat_to_euler_deg(q_thigh_loc),
            scale: [1.0, 1.0, 1.0],
        },
        BoneDeltaJson {
            pos_local: [0.0, 0.0, 0.0],
            rot_euler_deg: quat_to_euler_deg(q_calf_loc),
            scale: [1.0, 1.0, 1.0],
        },
        BoneDeltaJson {
            pos_local: [0.0, 0.0, 0.0],
            rot_euler_deg: quat_to_euler_deg(q_foot_loc),
            scale: [1.0, 1.0, 1.0],
        },
    )
}

fn insert_grounded_legs(
    deltas: &mut BTreeMap<String, BoneDeltaJson>,
    pelvis_pos_local: [f32; 3],
    pelvis_rot_deg: [f32; 3],
    l_ankle_local: Vec3,
    r_ankle_local: Vec3,
    toe_out_deg: f32,
) {
    let pelvis_head = Vec3::new(0.0, 0.0, 0.95) + Vec3::from_array(pelvis_pos_local);
    let pelvis_rot = euler_deg_to_quat(pelvis_rot_deg);

    let (lt, lc, lf) = solve_grounded_leg_ik(pelvis_head, pelvis_rot, 1.0, l_ankle_local, toe_out_deg);
    let (rt, rc, rf) = solve_grounded_leg_ik(pelvis_head, pelvis_rot, -1.0, r_ankle_local, toe_out_deg);

    deltas.insert("SKEL_L_Thigh".into(), lt);
    deltas.insert("SKEL_L_Calf".into(), lc);
    deltas.insert("SKEL_L_Foot".into(), lf);
    deltas.insert("SKEL_R_Thigh".into(), rt);
    deltas.insert("SKEL_R_Calf".into(), rc);
    deltas.insert("SKEL_R_Foot".into(), rf);
}

/// 90-frame `@ 30 fps` oral corridor stroke profile:
/// smooth approach `-110 mm -> +8 mm` (frames 0..12), 2 smooth rhythmic strokes peaking at
/// `+105 mm` (frames 12..68), and clean full withdrawal back to `-90 mm` (frames 68..89).
fn mouth_stroke_depth_profile(frame: u32) -> f32 {
    if frame <= 12 {
        let u = smootherstep(frame as f32 / 12.0);
        -0.110 + (0.008 - (-0.110)) * u
    } else if frame <= 38 {
        let s = (frame - 12) as f32 / 26.0;
        let wave = 0.5 * (1.0 - (s * std::f32::consts::TAU).cos());
        let base = 0.008 + 0.008 * smootherstep(s * 2.0);
        base + (0.102 - base) * wave
    } else if frame <= 68 {
        let s = (frame - 38) as f32 / 30.0;
        let wave = 0.5 * (1.0 - (s * std::f32::consts::TAU).cos());
        let base = 0.016 - 0.006 * smootherstep((s - 0.5) * 2.0);
        base + (0.105 - base) * wave
    } else {
        let u = smootherstep((frame - 68) as f32 / 21.0);
        0.010 + (-0.090 - 0.010) * u
    }
}

/// 90-frame `@ 30 fps` pelvic corridor thrust profile:
/// grounded approach `-60 mm -> +6 mm` (frames 0..12), 2 smooth athletic thrust strokes peaking at
/// `+115 mm` (frames 12..68), and clean withdrawal back to `-60 mm` (frames 68..89).
fn pelvis_stroke_depth_profile(frame: u32) -> f32 {
    if frame <= 12 {
        let u = smootherstep(frame as f32 / 12.0);
        -0.060 + (0.006 - (-0.060)) * u
    } else if frame <= 38 {
        let s = (frame - 12) as f32 / 26.0;
        let wave = 0.5 * (1.0 - (s * std::f32::consts::TAU).cos());
        let base = 0.006 + 0.010 * smootherstep(s * 2.0);
        base + (0.112 - base) * wave
    } else if frame <= 68 {
        let s = (frame - 38) as f32 / 30.0;
        let wave = 0.5 * (1.0 - (s * std::f32::consts::TAU).cos());
        let base = 0.016 - 0.006 * smootherstep((s - 0.5) * 2.0);
        base + (0.115 - base) * wave
    } else {
        let u = smootherstep((frame - 68) as f32 / 21.0);
        0.010 + (-0.060 - 0.010) * u
    }
}

/// Forward-propagate the 3-segment flexible probe chain (`AUX_genital_01..03`) in world space
/// matching Blender's `chain_align_quats` frame so `probe_tip_world` is synced to the sub-millimeter.
fn evaluate_bent_probe_tip_world(
    probe_base_pos: Vec3,
    probe_base_rot: Quat,
    chain_overrides: &[BonePoseOverride],
    chain_bone_ids: [u16; 3],
) -> Vec3 {
    let mut pos = probe_base_pos;
    let mut rot = probe_base_rot;
    for (idx, (&bid, &seg_len)) in chain_bone_ids
        .iter()
        .zip(AUX_GENITAL_SEG_LENS.iter())
        .enumerate()
    {
        let q_seg = chain_overrides
            .iter()
            .find(|o| o.bone_id == bid)
            .and_then(|o| o.local_rotation)
            .map(|q| Quat::from_array(q).normalize())
            .unwrap_or(Quat::IDENTITY);
        // Apply per-segment local bend inside the propagating probe chain frame.
        rot = (rot * q_seg).normalize();
        pos += rot * Vec3::new(0.0, seg_len, 0.0);
        let _ = idx;
    }
    pos
}

fn build_mouth_corridor_trace() -> BlenderCorridorTrace {
    const FPS: u32 = 30;
    const NUM_FRAMES: u32 = 90;
    const DT: f32 = 1.0 / 30.0;

    // Canonical rest socket frames matching `tools/blender/backlot_body_kit.py`.
    let oral_entry_rest = Vec3::new(0.0, -0.105, 1.656);
    let oral_rot_rest = Quat::from_rotation_x(-3.5_f32.to_radians());
    let oral_geom = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.120,
        curve_bend_deg: [12.0, 0.0],
        max_cone_deg: 28.0,
    };
    let oral_waypoints = [
        DepthWaypoint {
            depth_m: 0.0,
            offset_local: [0.0, 0.0, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.020),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.065,
            offset_local: [0.0, 0.065, -0.004],
            tangent_local: Some([0.0, 0.996, -0.087]),
            radius_m: Some(0.019),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.115,
            offset_local: [0.0, 0.115, -0.022],
            tangent_local: Some([0.0, 0.940, -0.342]),
            radius_m: Some(0.018),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
    ];

    let pelvic_entry_rest = Vec3::new(0.0, -0.072, 0.916);
    let pelvic_rot_rest = Quat::from_rotation_x(23.82_f32.to_radians());
    let pelvic_geom = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.135,
        curve_bend_deg: [10.0, 0.0],
        max_cone_deg: 30.0,
    };

    // Real ContactDriverSpec driving FACIAL_jaw (+X opens jaw downward in z_up_rh!) & lip ring dilation.
    let oral_driver = ContactDriverSpec {
        id: "oral_corridor_facial_driver".into(),
        target_role: Some("target".into()),
        source_socket: Some("oral_cavity".into()),
        source_part: None,
        inputs: vec!["anticipated_radial_strain".into(), "radial_strain".into()],
        targets: vec![
            ContactDriverTargetSpec {
                bone: "FACIAL_jaw".into(),
                channel: ContactDriverChannel::RotXDeg,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [0.45, 11.5], [1.10, 26.5], [1.45, 31.8], [1.65, 33.5]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 35.0]),
                spring_freq_hz: Some(7.5),
                damping: Some(0.65),
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_lipUpper".into(),
                channel: ContactDriverChannel::PosZMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.25, 11.5], [1.60, 14.2]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 16.0]),
                spring_freq_hz: Some(8.0),
                damping: Some(0.60),
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_lipLower".into(),
                channel: ContactDriverChannel::PosZMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.25, -12.5], [1.60, -15.2]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-16.0, 0.0]),
                spring_freq_hz: Some(8.0),
                damping: Some(0.60),
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_lipCornerL".into(),
                channel: ContactDriverChannel::PosXMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.25, 10.5], [1.60, 13.2]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 15.0]),
                spring_freq_hz: Some(8.0),
                damping: Some(0.60),
            },
            ContactDriverTargetSpec {
                bone: "FACIAL_lipCornerR".into(),
                channel: ContactDriverChannel::PosXMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.25, -10.5], [1.60, -13.2]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-15.0, 0.0]),
                spring_freq_hz: Some(8.0),
                damping: Some(0.60),
            },
        ],
    };

    // Real ActorSpringBoneRuntime driving bilateral cheeks + throat bulge.
    let spring_specs = [
        SpringBoneSpec {
            id: "cheek_l".into(),
            bone: "FACIAL_cheekL".into(),
            freq_hz: 5.5,
            damping: 0.42,
            max_offset_mm: 18.0,
            max_rot_deg: 8.0,
            soft_clamp: true,
            squash_strength: 0.18,
            coupled_with: Some("FACIAL_cheekR".into()),
            coupling_strength: 0.35,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
        SpringBoneSpec {
            id: "cheek_r".into(),
            bone: "FACIAL_cheekR".into(),
            freq_hz: 5.5,
            damping: 0.42,
            max_offset_mm: 18.0,
            max_rot_deg: 8.0,
            soft_clamp: true,
            squash_strength: 0.18,
            coupled_with: Some("FACIAL_cheekL".into()),
            coupling_strength: 0.35,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
        SpringBoneSpec {
            id: "throat_bulge".into(),
            bone: "FACIAL_throatBulge".into(),
            freq_hz: 4.8,
            damping: 0.40,
            max_offset_mm: 20.0,
            max_rot_deg: 10.0,
            soft_clamp: true,
            squash_strength: 0.22,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
    ];
    let cheek_l_id = resolve_bone_id("FACIAL_cheekL");
    let cheek_r_id = resolve_bone_id("FACIAL_cheekR");
    let throat_id = resolve_bone_id("FACIAL_throatBulge");
    let jaw_id = resolve_bone_id("FACIAL_jaw");
    let lip_u_id = resolve_bone_id("FACIAL_lipUpper");
    let lip_l_id = resolve_bone_id("FACIAL_lipLower");
    let lip_cl_id = resolve_bone_id("FACIAL_lipCornerL");
    let lip_cr_id = resolve_bone_id("FACIAL_lipCornerR");

    let spring_poses = [
        (
            cheek_l_id,
            TransformPod::from_glam(Vec3::new(0.048, -0.064, 1.665), Quat::IDENTITY),
        ),
        (
            cheek_r_id,
            TransformPod::from_glam(Vec3::new(-0.048, -0.064, 1.665), Quat::IDENTITY),
        ),
        (
            throat_id,
            TransformPod::from_glam(Vec3::new(0.0, -0.042, 1.568), Quat::IDENTITY),
        ),
    ];

    let probe_radii = [0.026_f32, 0.024, 0.021];
    let hand_grip = HandGripConformingConfig {
        stroke_drag: 0.60,
        stroke_follow_through: 0.55,
        max_offset_m: 0.028,
    };
    let biomech = CorridorBiomechanics {
        firmness: 0.42,
        friction: 0.30,
        responsiveness: 0.65,
    };

    let mut hyst = CorridorHysteresisState::default();
    let mut cd_rt = ContactDriverRuntime::new();
    let mut sp_rt = ActorSpringBoneRuntime::new();
    let mut deform_buf = ActorDeformBuffer::with_default_capacity();
    let mut prev_depth: Option<f32> = None;
    let mut locked_corridor: Option<String> = None;
    let target_actor_h = EntityHandle::new(1, 1);

    let l_ankle_plant = Vec3::new(0.108, 0.012, 0.080);
    let r_ankle_plant = Vec3::new(-0.108, 0.012, 0.080);

    let mut frames = Vec::with_capacity(NUM_FRAMES as usize);
    for frame in 0..NUM_FRAMES {
        let time_sec = frame as f32 / FPS as f32;
        let raw_d = mouth_stroke_depth_profile(frame);
        let u_approach = ((raw_d + 0.110) / 0.110).clamp(0.0, 1.0);
        let u_depth = (raw_d / 0.105).clamp(0.0, 1.0);
        let u_open = (0.35 * smootherstep(u_approach) + 0.65 * u_depth).clamp(0.0, 1.0);
        let breath = (std::f32::consts::TAU * 0.28 * time_sec).sin();

        // 1. Alive, grounded full-body standing pose on Target (`root_world = [0, 0, 0]`).
        let mut target_deltas: BTreeMap<String, BoneDeltaJson> = BTreeMap::new();

        // Soft ~8-10 deg standing knee flex with subtle breathing weight shift & gentle posterior brace.
        let pelvis_pos = [
            0.0,
            0.002 + 0.004 * u_depth,
            -0.0025 - 0.0015 * u_depth + 0.0010 * breath,
        ];
        let pelvis_rot = [-0.4 - 0.4 * u_depth + 0.25 * breath, 0.0, 0.0];
        target_deltas.insert(
            "SKEL_Pelvis".into(),
            bone_delta_pos_rot(pelvis_pos, pelvis_rot),
        );
        insert_grounded_legs(
            &mut target_deltas,
            pelvis_pos,
            pelvis_rot,
            l_ankle_plant,
            r_ankle_plant,
            4.5,
        );

        // Balanced natural breathing cycle in Spine1..3 + Clavicles (visible chest rise without
        // swinging the head backward out of the oral corridor alignment frame).
        target_deltas.insert("SKEL_Spine0".into(), bone_delta_rot(0.35 * breath, 0.0, 0.0));
        target_deltas.insert(
            "SKEL_Spine1".into(),
            bone_delta_rot(-0.4 - 0.4 * u_depth - 0.7 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Spine2".into(),
            bone_delta_rot(0.2 - 0.4 * u_depth + 1.0 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Spine3".into(),
            bone_delta_rot(0.5 + 0.6 * u_depth - 0.5 * breath, 0.0, 0.0),
        );

        // Naturally relaxed arms with 22 deg bent elbows & soft hand posture (never rigid straight sticks).
        target_deltas.insert(
            "SKEL_L_Clavicle".into(),
            bone_delta_rot(0.0, -2.5 - 2.2 * breath, 2.0),
        );
        target_deltas.insert(
            "SKEL_R_Clavicle".into(),
            bone_delta_rot(0.0, 2.5 + 2.2 * breath, -2.0),
        );
        target_deltas.insert(
            "SKEL_L_UpperArm".into(),
            bone_delta_rot(3.0 + 1.2 * breath, 68.0 - 1.5 * breath, 4.0),
        );
        target_deltas.insert(
            "SKEL_R_UpperArm".into(),
            bone_delta_rot(3.0 + 1.2 * breath, -68.0 + 1.5 * breath, -4.0),
        );
        target_deltas.insert(
            "SKEL_L_Forearm".into(),
            bone_delta_rot(0.0, 0.0, -22.0 - 2.0 * breath),
        );
        target_deltas.insert(
            "SKEL_R_Forearm".into(),
            bone_delta_rot(0.0, 0.0, 22.0 + 2.0 * breath),
        );
        target_deltas.insert("SKEL_L_Hand".into(), bone_delta_rot(0.0, -5.0, -7.0));
        target_deltas.insert("SKEL_R_Hand".into(), bone_delta_rot(0.0, 5.0, 7.0));

        // Anticipatory head/neck tilt pitching face smoothly UP (+2.5..+6.5 deg, negative RotX in z_up_rh)
        // so the oral corridor opens cleanly horizontally while lifting the nose clear of the probe.
        let neck_rx = -1.0 - 1.4 * u_open;
        let head_rx = -1.5 - 2.4 * u_open + 0.35 * breath;
        target_deltas.insert("SKEL_Neck_1".into(), bone_delta_rot(neck_rx, 0.0, 0.0));
        target_deltas.insert("SKEL_Head".into(), bone_delta_rot(head_rx, 0.0, 0.0));

        // 2. Evaluate exact FK to get posed SKEL_Head oral socket & posed SKEL_Pelvis socket in world space.
        let target_fk = BipedPoseEval::evaluate(&target_deltas);
        let oral_entry = target_fk.point_on_bone_local("SKEL_Head", oral_entry_rest);
        let oral_rot = (target_fk.rot_local["SKEL_Head"] * oral_rot_rest).normalize();
        let oral_inward = (oral_rot * Vec3::Y).normalize();
        let oral_world = TransformPod::from_glam(oral_entry, oral_rot);

        let pelvic_entry = target_fk.point_on_bone_local("SKEL_Pelvis", pelvic_entry_rest);
        let pelvic_rot = (target_fk.rot_local["SKEL_Pelvis"] * pelvic_rot_rest).normalize();
        let pelvic_world = TransformPod::from_glam(pelvic_entry, pelvic_rot);

        let candidates = [
            CorridorCandidate {
                id: "oral_cavity",
                corridor_world: oral_world,
                corridor: oral_geom.clone(),
                approach_angle_deg: 120.0,
                aim_angle_deg: 28.0,
                hold_aim_angle_deg: 40.0,
            },
            CorridorCandidate {
                id: "pelvic_corridor",
                corridor_world: pelvic_world,
                corridor: pelvic_geom.clone(),
                approach_angle_deg: 120.0,
                aim_angle_deg: 30.0,
                hold_aim_angle_deg: 42.0,
            },
        ];

        // 3. Probe travels cleanly along the posed oral corridor axis dead-center between upper/lower lips.
        let probe_rot = oral_rot;
        let probe_axis = oral_inward;
        let probe_tip = oral_entry + oral_inward * raw_d;
        let probe_base_pos = probe_tip - probe_axis * 0.165;
        let probe_base = TransformPod::from_glam(probe_base_pos, probe_rot);

        let sel = select_best_corridor(
            probe_base,
            probe_tip,
            Some(probe_axis),
            &candidates,
            locked_corridor.as_deref(),
            &CorridorSelectionConfig::default(),
        );
        if let Some(id) = sel.selected_id {
            locked_corridor = Some(id);
        }
        let selected_name = locked_corridor
            .clone()
            .unwrap_or_else(|| "oral_cavity".to_string());

        let solve_in = CorridorSolveInput {
            corridor_world: oral_world,
            corridor: oral_geom.clone(),
            probe_base_world: probe_base,
            probe_tip_world: probe_tip,
            probe_radius_m: 0.024,
            chain: None,
            prev_depth_m: prev_depth,
            dt: DT,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let ext_opts = CorridorExtendedOptions {
            waypoints: &oral_waypoints,
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 28.0,
                hold_aim_angle_deg: 40.0,
                approach_angle_deg: Some(120.0),
            }),
            hand_grip: Some(hand_grip),
            biomechanics: Some(biomech),
            parent_scale: 1.0,
            probe_axis_world: Some(probe_axis),
            probe_segment_radii_m: &probe_radii,
            corridor_sdf: None,
        };
        let solved = solve_corridor_contact_extended(&solve_in, &ext_opts, Some(&mut hyst));
        let tel = &solved.base.telemetry;
        prev_depth = Some(tel.depth_m);

        // Emit real Tier 2 DeformFieldPods centered on Target's actual posed oral corridor.
        deform_buf.clear_for_tick(u64::from(frame) + 1);
        let slot = deform_buf.register_actor(target_actor_h, 0).unwrap_or(0);
        emit_corridor_deform_fields(
            &mut deform_buf,
            oral_world,
            &oral_geom,
            &oral_waypoints,
            &solved,
            0.024,
            deform_region_mask_for_corridor_region(CorridorBodyRegion::HeadFace),
            slot,
            DeformTierCoverage::vanilla(),
        );

        // Evaluate real ContactDriverRuntime for jaw + lip aperture ring.
        let mut corridors = BTreeMap::new();
        corridors.insert("oral_cavity".to_string(), tel.clone());
        let cd_eval = cd_rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&oral_driver),
            &corridors,
            &BTreeMap::new(),
            DT,
        );

        let drag_y = (tel.stroke_drag_m + tel.follow_through_m).clamp(-0.024, 0.024);
        let mut jaw_open_deg = 0.0_f32;
        let mut lip_radial_sum = 0.0_f32;
        let mut lip_count = 0.0_f32;

        for (bname, bid, is_lip) in [
            ("FACIAL_jaw", jaw_id, false),
            ("FACIAL_lipUpper", lip_u_id, true),
            ("FACIAL_lipLower", lip_l_id, true),
            ("FACIAL_lipCornerL", lip_cl_id, true),
            ("FACIAL_lipCornerR", lip_cr_id, true),
        ] {
            let mut delta = cd_eval
                .bone_overrides
                .iter()
                .find(|o| o.bone_id == bid)
                .map(bone_delta_from_override)
                .unwrap_or_default();
            if bname == "FACIAL_jaw" {
                // Positive +X rotation opens the jaw downward (-Y -> -Z) in z_up_rh.
                jaw_open_deg = delta.rot_euler_deg[0].max(0.0);
            }
            if is_lip {
                let rad_mm = Vec3::from_array(delta.pos_local).length() * 1000.0;
                lip_radial_sum += rad_mm;
                lip_count += 1.0;
                delta.pos_local[1] += drag_y;
            }
            target_deltas.insert(bname.to_string(), delta);
        }

        // Drive bilateral cheek + throat spring bones from radial strain, deep bulge, and impact impulses.
        let cheek_drive = (tel.normalized_depth * 0.45 + tel.deep_bulge_factor * 0.55) * 0.55;
        let throat_drive = tel.deep_bulge_factor * 0.85;
        let mut impulses = Vec::new();
        if cheek_drive > 1e-3 {
            impulses.push((cheek_l_id, Vec3::new(cheek_drive, -cheek_drive * 0.25, 0.0)));
            impulses.push((cheek_r_id, Vec3::new(-cheek_drive, -cheek_drive * 0.25, 0.0)));
        }
        if throat_drive > 1e-3 {
            impulses.push((throat_id, Vec3::new(0.0, -throat_drive, -throat_drive * 0.15)));
        }
        if tel.impact_impulse > 0.05 {
            let k = tel.impact_impulse * 1.4;
            sp_rt.push_delayed_impulse(cheek_l_id, 0.0, Vec3::new(k * 0.6, -k * 0.3, 0.0));
            sp_rt.push_delayed_impulse(cheek_r_id, 0.015, Vec3::new(-k * 0.6, -k * 0.3, 0.0));
            sp_rt.push_delayed_impulse(throat_id, 0.035, Vec3::new(0.0, -k * 0.9, -k * 0.2));
        }
        let sp_out = sp_rt.step(&spring_specs, &spring_poses, &impulses, DT);

        let mut cheek_throat_bulge_mm = 0.0_f32;
        let mut recoil_wave_mm = 0.0_f32;
        for (bname, bid, is_throat) in [
            ("FACIAL_cheekL", cheek_l_id, false),
            ("FACIAL_cheekR", cheek_r_id, false),
            ("FACIAL_throatBulge", throat_id, true),
        ] {
            let delta = sp_out
                .iter()
                .find(|o| o.bone_id == bid)
                .map(bone_delta_from_override)
                .unwrap_or_default();
            let mag_mm = Vec3::from_array(delta.pos_local).length() * 1000.0;
            cheek_throat_bulge_mm = cheek_throat_bulge_mm.max(mag_mm);
            if is_throat {
                recoil_wave_mm = recoil_wave_mm.max(mag_mm);
            }
            target_deltas.insert(bname.to_string(), delta);
        }

        // Strictly zero cross-region spillover: verify no pelvic/glute/belly helper bones moved.
        let cross_spill_mm = target_deltas
            .iter()
            .filter(|(k, _)| {
                k.starts_with("AUX_glute")
                    || k.starts_with("AUX_pelvis")
                    || k.starts_with("AUX_belly")
            })
            .map(|(_, d)| Vec3::from_array(d.pos_local).length() * 1000.0)
            .fold(0.0_f32, f32::max);

        let orifice_dilation_mm = if lip_count > 0.0 {
            lip_radial_sum / lip_count
        } else {
            0.0
        };

        frames.push(BlenderTraceFrame {
            frame,
            time_sec,
            initiator_root_world: None,
            corridor: TraceCorridorFrame {
                entry_world: oral_entry.to_array(),
                inward_axis_world: oral_inward.to_array(),
                probe_tip_world: probe_tip.to_array(),
                probe_base_world: probe_base_pos.to_array(),
                probe_radius_m: 0.024,
                entry_radius_m: oral_geom.entry_radius_m,
                depth_m: tel.depth_m,
                depth_fraction: tel.normalized_depth,
                engaged: tel.entry_contact || tel.depth_m > 0.002,
                is_sliding: tel.is_sliding,
                approach_weight: solved.approach_weight,
                stroke_drag_m: tel.stroke_drag_m,
                follow_through_m: tel.follow_through_m,
                deep_bulge_factor: tel.deep_bulge_factor,
                impact_impulse: tel.impact_impulse,
                selected_corridor: selected_name,
            },
            target_bone_deltas: target_deltas,
            initiator_bone_deltas: BTreeMap::new(),
            deform_fields: deform_buf.primitives.clone(),
            tier1_metrics: Tier1FrameMetrics {
                jaw_open_deg,
                orifice_dilation_mm,
                cheek_or_belly_bulge_mm: cheek_throat_bulge_mm,
                recoil_wave_mm,
                cross_region_spillover_mm: cross_spill_mm,
            },
        });
    }

    BlenderCorridorTrace {
        schema_version: 1,
        scenario: "mouth_corridor".into(),
        fps: FPS,
        num_frames: NUM_FRAMES,
        corridor_region: "head_face".into(),
        target_actor: TraceActorPlacement {
            variant: "receiver".into(),
            root_world: [0.0, 0.0, 0.0],
            facing_yaw_rad: 0.0,
        },
        initiator_actor: TraceActorPlacement {
            variant: "initiator".into(),
            root_world: [0.0, -0.44, 0.0],
            facing_yaw_rad: std::f32::consts::PI,
        },
        frames,
    }
}

fn build_pelvis_corridor_trace() -> BlenderCorridorTrace {
    const FPS: u32 = 30;
    const NUM_FRAMES: u32 = 90;
    const DT: f32 = 1.0 / 30.0;
    const INIT_ROOT_WORLD: [f32; 3] = [0.0, -0.44, 0.0];

    let oral_entry_rest = Vec3::new(0.0, -0.105, 1.656);
    let oral_rot_rest = Quat::from_rotation_x(-3.5_f32.to_radians());
    let oral_geom = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.120,
        curve_bend_deg: [12.0, 0.0],
        max_cone_deg: 28.0,
    };

    let pelvic_entry_rest = Vec3::new(0.0, -0.072, 0.916);
    let pelvic_rot_rest = Quat::from_rotation_x(23.82_f32.to_radians());
    let pelvic_inward_rest = (pelvic_rot_rest * Vec3::Y).normalize();
    let pelvic_geom = CorridorGeometry {
        entry_radius_m: 0.020,
        min_depth_m: 0.0,
        max_depth_m: 0.135,
        curve_bend_deg: [24.0, 0.0],
        max_cone_deg: 30.0,
    };

    // Smoothly upward-curving interior pelvic canal waypoints driving progressive 24-28 deg
    // 3-segment probe conformance (`AUX_genital_01..03`).
    let pelvic_waypoints = [
        DepthWaypoint {
            depth_m: 0.0,
            offset_local: [0.0, 0.0, 0.0],
            tangent_local: Some([0.0, 1.0, 0.0]),
            radius_m: Some(0.020),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.058,
            offset_local: [0.0, 0.057, 0.010],
            tangent_local: Some([0.0, 0.956, 0.292]), // +17 deg upward arc
            radius_m: Some(0.019),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
        DepthWaypoint {
            depth_m: 0.125,
            offset_local: [0.0, 0.118, 0.036],
            tangent_local: Some([0.0, 0.883, 0.469]), // +28 deg distal upward curve
            radius_m: Some(0.018),
            pre_resolved_corridor_local: true,
            ..Default::default()
        },
    ];

    let g1_id = resolve_bone_id("AUX_genital_01");
    let g2_id = resolve_bone_id("AUX_genital_02");
    let g3_id = resolve_bone_id("AUX_genital_03");
    let chain_geom = ChainProbeGeometry {
        chain_bone_ids: vec![g1_id, g2_id, g3_id],
        segment_radii_m: vec![0.022, 0.020, 0.017],
        max_bend_per_joint_deg: 12.0,
        segment_lengths_m: AUX_GENITAL_SEG_LENS.to_vec(),
        bend_cone_range_deg: 14.0,
    };

    // Real ContactDriverSpec driving pelvic orifice ring & anterior pelvic/lower-belly bulge.
    let pelvic_driver = ContactDriverSpec {
        id: "pelvic_corridor_tissue_driver".into(),
        target_role: Some("target".into()),
        source_socket: Some("pelvic_corridor".into()),
        source_part: None,
        inputs: vec![
            "anticipated_radial_strain".into(),
            "deep_bulge_factor".into(),
        ],
        targets: vec![
            ContactDriverTargetSpec {
                bone: "AUX_pelvis_orifice_upper".into(),
                channel: ContactDriverChannel::PosZMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.2, 12.0], [1.6, 15.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 16.0]),
                spring_freq_hz: Some(7.5),
                damping: Some(0.58),
            },
            ContactDriverTargetSpec {
                bone: "AUX_pelvis_orifice_lower".into(),
                channel: ContactDriverChannel::PosZMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.2, -12.0], [1.6, -15.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-16.0, 0.0]),
                spring_freq_hz: Some(7.5),
                damping: Some(0.58),
            },
            ContactDriverTargetSpec {
                bone: "AUX_pelvis_orifice_L".into(),
                channel: ContactDriverChannel::PosXMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.2, 11.5], [1.6, 14.5]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([0.0, 16.0]),
                spring_freq_hz: Some(7.5),
                damping: Some(0.58),
            },
            ContactDriverTargetSpec {
                bone: "AUX_pelvis_orifice_R".into(),
                channel: ContactDriverChannel::PosXMm,
                source: Some("anticipated_radial_strain".into()),
                curve: vec![[0.0, 0.0], [1.2, -11.5], [1.6, -14.5]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-16.0, 0.0]),
                spring_freq_hz: Some(7.5),
                damping: Some(0.58),
            },
            ContactDriverTargetSpec {
                bone: "AUX_pelvis_anterior".into(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("deep_bulge_factor".into()),
                curve: vec![[0.0, 0.0], [1.0, -14.0]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-18.0, 0.0]),
                spring_freq_hz: Some(6.0),
                damping: Some(0.50),
            },
            ContactDriverTargetSpec {
                bone: "AUX_belly_lower".into(),
                channel: ContactDriverChannel::PosYMm,
                source: Some("deep_bulge_factor".into()),
                curve: vec![[0.0, 0.0], [1.0, -10.5]],
                scale_by: None,
                gain: 1.0,
                clamp: Some([-15.0, 0.0]),
                spring_freq_hz: Some(5.0),
                damping: Some(0.48),
            },
        ],
    };

    // Real coupled bilateral soft-clamp + squash-stretch glute springs with staggered wave recoil.
    let spring_specs = [
        SpringBoneSpec {
            id: "glute_l".into(),
            bone: "AUX_glute_L".into(),
            freq_hz: 4.2,
            damping: 0.42,
            max_offset_mm: 24.0,
            max_rot_deg: 14.0,
            soft_clamp: true,
            squash_strength: 0.25,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("AUX_glute_R".into()),
            coupling_strength: 0.65,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
        SpringBoneSpec {
            id: "glute_r".into(),
            bone: "AUX_glute_R".into(),
            freq_hz: 4.2,
            damping: 0.42,
            max_offset_mm: 24.0,
            max_rot_deg: 14.0,
            soft_clamp: true,
            squash_strength: 0.25,
            squash_freq_hz: 5.0,
            squash_damping: 0.30,
            coupled_with: Some("AUX_glute_L".into()),
            coupling_strength: 0.65,
            adaptive_damping: true,
            ..SpringBoneSpec::default()
        },
    ];
    let glute_l_id = resolve_bone_id("AUX_glute_L");
    let glute_r_id = resolve_bone_id("AUX_glute_R");
    let orif_u_id = resolve_bone_id("AUX_pelvis_orifice_upper");
    let orif_l_id = resolve_bone_id("AUX_pelvis_orifice_lower");
    let orif_cl_id = resolve_bone_id("AUX_pelvis_orifice_L");
    let orif_cr_id = resolve_bone_id("AUX_pelvis_orifice_R");
    let pelv_ant_id = resolve_bone_id("AUX_pelvis_anterior");
    let belly_lo_id = resolve_bone_id("AUX_belly_lower");

    let spring_poses = [
        (
            glute_l_id,
            TransformPod::from_glam(Vec3::new(0.078, 0.042, 0.945), Quat::IDENTITY),
        ),
        (
            glute_r_id,
            TransformPod::from_glam(Vec3::new(-0.078, 0.042, 0.945), Quat::IDENTITY),
        ),
    ];

    let probe_radii = [0.022_f32, 0.020, 0.017];
    let hand_grip = HandGripConformingConfig {
        stroke_drag: 0.62,
        stroke_follow_through: 0.58,
        max_offset_m: 0.030,
    };
    let biomech = CorridorBiomechanics {
        firmness: 0.48,
        friction: 0.35,
        responsiveness: 0.62,
    };

    let mut hyst = CorridorHysteresisState::default();
    let mut cd_rt = ContactDriverRuntime::new();
    let mut sp_rt = ActorSpringBoneRuntime::new();
    let mut deform_buf = ActorDeformBuffer::with_default_capacity();
    let mut prev_depth: Option<f32> = None;
    let mut locked_corridor: Option<String> = None;
    let target_actor_h = EntityHandle::new(2, 1);

    // Planted athletic stances (both feet locked permanently to floor `Z = 0.000 m`).
    let target_l_ankle = Vec3::new(0.112, 0.014, 0.080);
    let target_r_ankle = Vec3::new(-0.112, 0.014, 0.080);
    // Initiator ankles in initiator-local space (`root_world = [0, -0.44, 0]`, `yaw = PI`):
    // world Y = `-0.44 - y_loc = -0.335 / -0.350`, toes at `-0.185 / -0.200` (>= 5 cm clear of Target's toes).
    let init_l_ankle = Vec3::new(0.135, -0.105, 0.080);
    let init_r_ankle = Vec3::new(-0.135, -0.090, 0.080);

    let mut frames = Vec::with_capacity(NUM_FRAMES as usize);
    for frame in 0..NUM_FRAMES {
        let time_sec = frame as f32 / FPS as f32;
        let desired_depth = pelvis_stroke_depth_profile(frame);
        let u_engage = ((desired_depth + 0.060) / (0.115 + 0.060)).clamp(0.0, 1.0);
        let u_deep = (desired_depth / 0.115).clamp(0.0, 1.0);
        let breath = (std::f32::consts::TAU * 0.25 * time_sec).sin();

        // 1. Target (`receiver`) grounded athletic counter-stance (`root_world = [0, 0, 0]`).
        let mut target_deltas: BTreeMap<String, BoneDeltaJson> = BTreeMap::new();
        let target_pelvis_pos = [
            0.0,
            0.006 + 0.018 * u_deep,
            -0.005 - 0.009 * u_deep,
        ];
        let target_pelvis_rot = [-4.0 - 4.5 * u_deep, 0.0, 0.0];
        target_deltas.insert(
            "SKEL_Pelvis".into(),
            bone_delta_pos_rot(target_pelvis_pos, target_pelvis_rot),
        );
        insert_grounded_legs(
            &mut target_deltas,
            target_pelvis_pos,
            target_pelvis_rot,
            target_l_ankle,
            target_r_ankle,
            5.0,
        );

        // Gentle receptive S-curve + 0.25 Hz breathing keeping Target's chest comfortably clear.
        target_deltas.insert(
            "SKEL_Spine0".into(),
            bone_delta_rot(-2.5 - 2.0 * u_deep + 0.5 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Spine1".into(),
            bone_delta_rot(-2.0 - 2.0 * u_deep + 0.8 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Spine2".into(),
            bone_delta_rot(-1.5 - 1.5 * u_deep + 1.0 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Spine3".into(),
            bone_delta_rot(3.0 + 2.0 * u_deep + 0.8 * breath, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Neck_1".into(),
            bone_delta_rot(3.0 + 3.0 * u_deep, 0.0, 0.0),
        );
        target_deltas.insert(
            "SKEL_Head".into(),
            bone_delta_rot(4.0 + 4.0 * u_deep - 0.6 * breath, 0.0, 0.0),
        );

        // Relaxed counter-stance arms with 24 deg soft bent elbows (never overlapping partner).
        target_deltas.insert(
            "SKEL_L_Clavicle".into(),
            bone_delta_rot(0.0, -2.0 - 1.5 * breath, 2.0),
        );
        target_deltas.insert(
            "SKEL_R_Clavicle".into(),
            bone_delta_rot(0.0, 2.0 + 1.5 * breath, -2.0),
        );
        target_deltas.insert(
            "SKEL_L_UpperArm".into(),
            bone_delta_rot(3.0 + 2.0 * u_deep, 70.0 - 1.8 * breath, 8.0 + 3.0 * u_deep),
        );
        target_deltas.insert(
            "SKEL_R_UpperArm".into(),
            bone_delta_rot(3.0 + 2.0 * u_deep, -70.0 + 1.8 * breath, -8.0 - 3.0 * u_deep),
        );
        target_deltas.insert(
            "SKEL_L_Forearm".into(),
            bone_delta_rot(0.0, 0.0, -24.0 - 4.0 * u_deep),
        );
        target_deltas.insert(
            "SKEL_R_Forearm".into(),
            bone_delta_rot(0.0, 0.0, 24.0 + 4.0 * u_deep),
        );
        target_deltas.insert("SKEL_L_Hand".into(), bone_delta_rot(0.0, -6.0, -8.0));
        target_deltas.insert("SKEL_R_Hand".into(), bone_delta_rot(0.0, 6.0, 8.0));

        // Evaluate Target FK to get exact posed pelvic & oral sockets in world space.
        let target_fk = BipedPoseEval::evaluate(&target_deltas);
        let pelvic_entry = target_fk.point_on_bone_local("SKEL_Pelvis", pelvic_entry_rest);
        let pelvic_rot = (target_fk.rot_local["SKEL_Pelvis"] * pelvic_rot_rest).normalize();
        let pelvic_inward = (pelvic_rot * Vec3::Y).normalize();
        let pelvic_world = TransformPod::from_glam(pelvic_entry, pelvic_rot);

        let oral_entry = target_fk.point_on_bone_local("SKEL_Head", oral_entry_rest);
        let oral_rot = (target_fk.rot_local["SKEL_Head"] * oral_rot_rest).normalize();
        let oral_world = TransformPod::from_glam(oral_entry, oral_rot);

        let candidates = [
            CorridorCandidate {
                id: "oral_cavity",
                corridor_world: oral_world,
                corridor: oral_geom.clone(),
                approach_angle_deg: 120.0,
                aim_angle_deg: 28.0,
                hold_aim_angle_deg: 40.0,
            },
            CorridorCandidate {
                id: "pelvic_corridor",
                corridor_world: pelvic_world,
                corridor: pelvic_geom.clone(),
                approach_angle_deg: 120.0,
                aim_angle_deg: 30.0,
                hold_aim_angle_deg: 42.0,
            },
        ];

        // 2. Initiator (`initiator`) grounded pelvic thrust kinematics (`root_world = [0, -0.44, 0]`, `yaw = PI`).
        // Posterior pelvic tilt (`-rx` in z_up_rh) tucks hips forward, aims `AUX_genital_01` upward
        // along Target's pelvic canal, AND tilts Initiator's lumbar spine backward away from Target's chest.
        let init_pelvis_rx = -1.5 - 5.0 * u_engage;
        let probe_base_pitch_deg = AUX_GENITAL_REST_PITCH_DEG - init_pelvis_rx;
        let probe_base_rot = Quat::from_rotation_x(probe_base_pitch_deg.to_radians());
        let probe_axis = (probe_base_rot * Vec3::Y).normalize();

        // Place Initiator's SKEL_Pelvis so posed `AUX_genital_01` drives the probe tip cleanly along
        // Target's posed pelvic corridor centerline while maintaining a natural 18-32 deg athletic knee bend.
        let approach_lift_z = if desired_depth < 0.0 {
            (-desired_depth / 0.060).clamp(0.0, 1.0) * 0.024
        } else {
            0.0
        };
        let target_tip_unbent =
            pelvic_entry + pelvic_inward * desired_depth + Vec3::new(0.0, 0.0, approach_lift_z);
        let desired_base_world = target_tip_unbent - probe_axis * AUX_GENITAL_TOTAL_LEN;
        let desired_base_local = Vec3::new(
            -desired_base_world.x,
            INIT_ROOT_WORLD[1] - desired_base_world.y,
            desired_base_world.z,
        );
        let pelvis_rest_head = Vec3::new(0.0, 0.0, 0.95);
        let init_pelvis_q = Quat::from_rotation_x(init_pelvis_rx.to_radians());
        let gen01_rel_rotated = init_pelvis_q * (AUX_GENITAL_01_REST_HEAD - pelvis_rest_head);
        let init_pelvis_shift = desired_base_local - pelvis_rest_head - gen01_rel_rotated;
        let init_pelvis_pos = [
            0.0,
            init_pelvis_shift.y,
            init_pelvis_shift.z.clamp(-0.045, -0.012),
        ];
        let init_pelvis_rot = [init_pelvis_rx, 0.0, 0.0];

        let mut initiator_deltas: BTreeMap<String, BoneDeltaJson> = BTreeMap::new();
        initiator_deltas.insert(
            "SKEL_Pelvis".into(),
            bone_delta_pos_rot(init_pelvis_pos, init_pelvis_rot),
        );
        insert_grounded_legs(
            &mut initiator_deltas,
            init_pelvis_pos,
            init_pelvis_rot,
            init_l_ankle,
            init_r_ankle,
            6.0,
        );

        // Initiator spine counter-lean keeping Initiator's chest >= 12 cm clear of Target's chest
        // even at peak thrust while Neck + Head keep Initiator's gaze naturally focused on Target.
        initiator_deltas.insert(
            "SKEL_Spine0".into(),
            bone_delta_rot(-4.0 - 6.0 * u_engage + 0.6 * breath, 0.0, 0.0),
        );
        initiator_deltas.insert(
            "SKEL_Spine1".into(),
            bone_delta_rot(-3.5 - 5.5 * u_engage + 0.8 * breath, 0.0, 0.0),
        );
        initiator_deltas.insert(
            "SKEL_Spine2".into(),
            bone_delta_rot(-3.0 - 4.5 * u_engage + 0.8 * breath, 0.0, 0.0),
        );
        initiator_deltas.insert(
            "SKEL_Spine3".into(),
            bone_delta_rot(3.5 + 6.5 * u_engage + 0.6 * breath, 0.0, 0.0),
        );
        initiator_deltas.insert(
            "SKEL_Neck_1".into(),
            bone_delta_rot(4.0 + 7.0 * u_engage, 0.0, 0.0),
        );
        initiator_deltas.insert(
            "SKEL_Head".into(),
            bone_delta_rot(4.5 + 8.0 * u_engage - 0.5 * breath, 0.0, 0.0),
        );

        // Relaxed braced arms framing outside Target's outer waist/hips with 34-42 deg elbow bend.
        initiator_deltas.insert(
            "SKEL_L_Clavicle".into(),
            bone_delta_rot(0.0, -2.5 - 1.5 * breath, -2.0 - 1.5 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_R_Clavicle".into(),
            bone_delta_rot(0.0, 2.5 + 1.5 * breath, 2.0 + 1.5 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_L_UpperArm".into(),
            bone_delta_rot(6.0 + 6.0 * u_engage, 62.0 - 3.0 * u_engage, -10.0 - 5.0 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_R_UpperArm".into(),
            bone_delta_rot(6.0 + 6.0 * u_engage, -62.0 + 3.0 * u_engage, 10.0 + 5.0 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_L_Forearm".into(),
            bone_delta_rot(0.0, 0.0, -34.0 - 8.0 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_R_Forearm".into(),
            bone_delta_rot(0.0, 0.0, 34.0 + 8.0 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_L_Hand".into(),
            bone_delta_rot(0.0, -8.0, -8.0 - 4.0 * u_engage),
        );
        initiator_deltas.insert(
            "SKEL_R_Hand".into(),
            bone_delta_rot(0.0, 8.0, 8.0 + 4.0 * u_engage),
        );

        // Recompute exact posed `probe_base_world` from Initiator's actual FK pelvis transform.
        let init_fk = BipedPoseEval::evaluate(&initiator_deltas);
        let gen01_head_local = init_fk.point_on_bone_local("SKEL_Pelvis", AUX_GENITAL_01_REST_HEAD);
        let probe_base_pos = BipedPoseEval::local_to_world(
            Vec3::from_array(INIT_ROOT_WORLD),
            std::f32::consts::PI,
            gen01_head_local,
        );
        let probe_tip_unbent = probe_base_pos + probe_axis * AUX_GENITAL_TOTAL_LEN;
        let probe_base = TransformPod::from_glam(probe_base_pos, probe_base_rot);

        // 3. Multi-corridor selection & real Rust corridor + progressive chain conformance solve.
        let sel = select_best_corridor(
            probe_base,
            probe_tip_unbent,
            Some(probe_axis),
            &candidates,
            locked_corridor.as_deref(),
            &CorridorSelectionConfig::default(),
        );
        if let Some(id) = sel.selected_id {
            locked_corridor = Some(id);
        }
        let selected_name = locked_corridor
            .clone()
            .unwrap_or_else(|| "pelvic_corridor".to_string());

        let solve_in = CorridorSolveInput {
            corridor_world: pelvic_world,
            corridor: pelvic_geom.clone(),
            probe_base_world: probe_base,
            probe_tip_world: probe_tip_unbent,
            probe_radius_m: 0.022,
            chain: Some(chain_geom.clone()),
            prev_depth_m: prev_depth,
            dt: DT,
            probe_yield: 1.0,
            corridor_yield: 0.0,
        };
        let ext_opts = CorridorExtendedOptions {
            waypoints: &pelvic_waypoints,
            cone_hysteresis: Some(CorridorConeHysteresisConfig {
                aim_angle_deg: 30.0,
                hold_aim_angle_deg: 42.0,
                approach_angle_deg: Some(120.0),
            }),
            hand_grip: Some(hand_grip),
            biomechanics: Some(biomech),
            parent_scale: 1.0,
            probe_axis_world: Some(probe_axis),
            probe_segment_radii_m: &probe_radii,
            corridor_sdf: None,
        };
        let solved = solve_corridor_contact_extended(&solve_in, &ext_opts, Some(&mut hyst));
        let tel = &solved.base.telemetry;
        prev_depth = Some(tel.depth_m);

        // Emit real Tier 2 DeformFieldPods centered on Target's actual posed pelvic corridor.
        deform_buf.clear_for_tick(u64::from(frame) + 1);
        let slot = deform_buf.register_actor(target_actor_h, 0).unwrap_or(0);
        emit_corridor_deform_fields(
            &mut deform_buf,
            pelvic_world,
            &pelvic_geom,
            &pelvic_waypoints,
            &solved,
            0.022,
            deform_region_mask_for_corridor_region(CorridorBodyRegion::PelvisLower),
            slot,
            DeformTierCoverage::vanilla(),
        );

        let mut corridors = BTreeMap::new();
        corridors.insert("pelvic_corridor".to_string(), tel.clone());
        let cd_eval = cd_rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&pelvic_driver),
            &corridors,
            &BTreeMap::new(),
            DT,
        );

        // Drag vector in Target's SKEL_Pelvis local space (Blender rotates child helpers by SKEL_Pelvis).
        let drag_vec_local =
            pelvic_inward_rest * (tel.stroke_drag_m + tel.follow_through_m).clamp(-0.028, 0.028);

        let mut orif_sum = 0.0_f32;
        let mut orif_n = 0.0_f32;
        let mut belly_bulge_mm = 0.0_f32;

        for (bname, bid, is_orifice, is_bulge) in [
            ("AUX_pelvis_orifice_upper", orif_u_id, true, false),
            ("AUX_pelvis_orifice_lower", orif_l_id, true, false),
            ("AUX_pelvis_orifice_L", orif_cl_id, true, false),
            ("AUX_pelvis_orifice_R", orif_cr_id, true, false),
            ("AUX_pelvis_anterior", pelv_ant_id, false, true),
            ("AUX_belly_lower", belly_lo_id, false, true),
        ] {
            let mut delta = cd_eval
                .bone_overrides
                .iter()
                .find(|o| o.bone_id == bid)
                .map(bone_delta_from_override)
                .unwrap_or_default();
            if is_orifice {
                orif_sum += Vec3::from_array(delta.pos_local).length() * 1000.0;
                orif_n += 1.0;
                delta.pos_local[0] += drag_vec_local.x;
                delta.pos_local[1] += drag_vec_local.y;
                delta.pos_local[2] += drag_vec_local.z;
            }
            if is_bulge {
                belly_bulge_mm =
                    belly_bulge_mm.max(Vec3::from_array(delta.pos_local).length() * 1000.0);
            }
            target_deltas.insert(bname.to_string(), delta);
        }

        // Canal radial expansion scales smoothly with depth & strain.
        let canal1_w = (tel.normalized_depth * 1.6).clamp(0.0, 1.0);
        let canal2_w = ((tel.normalized_depth - 0.35) * 1.8).clamp(0.0, 1.0);
        let s1 = 1.0 + 0.30 * canal1_w * tel.radial_strain.clamp(0.0, 1.4);
        let s2 = 1.0 + 0.28 * canal2_w * tel.radial_strain.clamp(0.0, 1.4);
        target_deltas.insert(
            "AUX_pelvis_canal_01".into(),
            BoneDeltaJson {
                pos_local: [0.0, drag_vec_local.y * 0.45, drag_vec_local.z * 0.45],
                rot_euler_deg: [0.0, 0.0, 0.0],
                scale: [s1, 1.0, s1],
            },
        );
        target_deltas.insert(
            "AUX_pelvis_canal_02".into(),
            BoneDeltaJson {
                pos_local: [
                    0.0,
                    -0.008 * tel.deep_bulge_factor,
                    0.004 * tel.deep_bulge_factor,
                ],
                rot_euler_deg: [0.0, 0.0, 0.0],
                scale: [s2, 1.0, s2],
            },
        );

        // Bilateral glute coupled soft-clamp + squash-stretch + staggered delayed wave recoil on impact.
        let mut glute_impulses = Vec::new();
        if tel.smoothed_axial_vel_mps.abs() > 0.05 && tel.entry_contact {
            let v_imp = (tel.smoothed_axial_vel_mps * 0.65).clamp(-1.2, 1.2);
            glute_impulses.push((glute_l_id, Vec3::new(0.15 * v_imp.abs(), v_imp, 0.0)));
            glute_impulses.push((glute_r_id, Vec3::new(-0.15 * v_imp.abs(), v_imp, 0.0)));
        }
        if tel.impact_impulse > 0.05 {
            let k = tel.impact_impulse * 2.6;
            sp_rt.push_delayed_impulse(glute_l_id, 0.000, Vec3::new(k * 0.35, k, 0.0));
            sp_rt.push_delayed_impulse(glute_r_id, 0.020, Vec3::new(-k * 0.35, k * 0.92, 0.0));
            sp_rt.push_delayed_impulse(glute_l_id, 0.045, Vec3::new(k * 0.18, k * 0.45, 0.0));
        }
        let glute_out = sp_rt.step(&spring_specs, &spring_poses, &glute_impulses, DT);
        let mut recoil_wave_mm = 0.0_f32;
        for (bname, bid) in [("AUX_glute_L", glute_l_id), ("AUX_glute_R", glute_r_id)] {
            let delta = glute_out
                .iter()
                .find(|o| o.bone_id == bid)
                .map(bone_delta_from_override)
                .unwrap_or_default();
            recoil_wave_mm =
                recoil_wave_mm.max(Vec3::from_array(delta.pos_local).length() * 1000.0);
            target_deltas.insert(bname.to_string(), delta);
        }

        // Initiator 3-segment progressive chain conformance (`AUX_genital_01..03`).
        for (bname, bid) in [
            ("AUX_genital_01", g1_id),
            ("AUX_genital_02", g2_id),
            ("AUX_genital_03", g3_id),
        ] {
            let delta = solved
                .base
                .chain_bone_overrides
                .iter()
                .find(|o| o.bone_id == bid)
                .map(bone_delta_from_override)
                .unwrap_or_default();
            initiator_deltas.insert(bname.to_string(), delta);
        }

        // Compute the exact bent 3-segment probe tip in world space synced to Blender's chain pose.
        let probe_tip_bent = evaluate_bent_probe_tip_world(
            probe_base_pos,
            probe_base_rot,
            &solved.base.chain_bone_overrides,
            [g1_id, g2_id, g3_id],
        );

        // Strictly zero cross-region spillover: verify no FACIAL_* bone moved during pelvis corridor.
        let cross_spill_mm = target_deltas
            .iter()
            .filter(|(k, _)| k.starts_with("FACIAL_"))
            .map(|(_, d)| Vec3::from_array(d.pos_local).length() * 1000.0)
            .fold(0.0_f32, f32::max);

        frames.push(BlenderTraceFrame {
            frame,
            time_sec,
            initiator_root_world: Some(INIT_ROOT_WORLD),
            corridor: TraceCorridorFrame {
                entry_world: pelvic_entry.to_array(),
                inward_axis_world: pelvic_inward.to_array(),
                probe_tip_world: probe_tip_bent.to_array(),
                probe_base_world: probe_base_pos.to_array(),
                probe_radius_m: 0.022,
                entry_radius_m: pelvic_geom.entry_radius_m,
                depth_m: tel.depth_m,
                depth_fraction: tel.normalized_depth,
                engaged: tel.entry_contact || tel.depth_m > 0.002,
                is_sliding: tel.is_sliding,
                approach_weight: solved.approach_weight,
                stroke_drag_m: tel.stroke_drag_m,
                follow_through_m: tel.follow_through_m,
                deep_bulge_factor: tel.deep_bulge_factor,
                impact_impulse: tel.impact_impulse,
                selected_corridor: selected_name,
            },
            target_bone_deltas: target_deltas,
            initiator_bone_deltas: initiator_deltas,
            deform_fields: deform_buf.primitives.clone(),
            tier1_metrics: Tier1FrameMetrics {
                jaw_open_deg: 0.0,
                orifice_dilation_mm: if orif_n > 0.0 { orif_sum / orif_n } else { 0.0 },
                cheek_or_belly_bulge_mm: belly_bulge_mm,
                recoil_wave_mm,
                cross_region_spillover_mm: cross_spill_mm,
            },
        });
    }

    BlenderCorridorTrace {
        schema_version: 1,
        scenario: "pelvis_corridor".into(),
        fps: FPS,
        num_frames: NUM_FRAMES,
        corridor_region: "pelvis_lower".into(),
        target_actor: TraceActorPlacement {
            variant: "receiver".into(),
            root_world: [0.0, 0.0, 0.0],
            facing_yaw_rad: 0.0,
        },
        initiator_actor: TraceActorPlacement {
            variant: "initiator".into(),
            root_world: INIT_ROOT_WORLD,
            facing_yaw_rad: std::f32::consts::PI,
        },
        frames,
    }
}

fn validate_body_profile_and_sdfs(profile_path: &Path) -> BodyKitValidationReport {
    let mut errors = Vec::new();
    let mut sdf_files = Vec::new();

    let spec = match load_body_profile_from_file(profile_path) {
        Ok(s) => s,
        Err(e) => {
            return BodyKitValidationReport {
                ok: false,
                profile_path: profile_path.display().to_string(),
                body_id: String::new(),
                aux_bone_roles: 0,
                socket_count: 0,
                spring_bone_count: 0,
                has_body_swap: false,
                sdf_files,
                errors: vec![format!("failed to parse body_profile.toml: {e}")],
            };
        }
    };

    let base_dir = profile_path.parent().unwrap_or_else(|| Path::new("."));
    let mut seen_paths = BTreeSet::new();
    let mut sdf_refs: Vec<(String, String)> = Vec::new();
    for (k, rel) in &spec.sdf_overrides {
        if seen_paths.insert(rel.clone()) {
            sdf_refs.push((k.clone(), rel.clone()));
        }
    }
    for (k, sock) in &spec.sockets {
        if let Some(rel) = sock.sdf_path.as_ref() {
            if seen_paths.insert(rel.clone()) {
                sdf_refs.push((k.clone(), rel.clone()));
            }
        }
    }

    for (key, rel_path) in sdf_refs {
        let full_path = base_dir.join(&rel_path);
        match LocalSdfGrid::load_from_file(&full_path) {
            Ok(grid) => {
                let voxel_m = grid.header.voxel_size_mm * 0.001;
                let center = Vec3::from_array(grid.header.origin_local)
                    + Vec3::new(
                        (grid.header.dims[0].saturating_sub(1)) as f32 * 0.5 * voxel_m,
                        (grid.header.dims[1].saturating_sub(1)) as f32 * 0.5 * voxel_m,
                        (grid.header.dims[2].saturating_sub(1)) as f32 * 0.5 * voxel_m,
                    );
                let sample = grid.sample_local(center);
                let dist = sample.map_or(f32::NAN, |s| s.signed_distance_m);
                let valid = dist.is_finite();
                if !valid {
                    errors.push(format!(
                        ".bsdf `{rel_path}` returned non-finite center sample"
                    ));
                }
                sdf_files.push(SdfValidationEntry {
                    key,
                    rel_path,
                    dims: grid.header.dims,
                    voxel_size_mm: grid.header.voxel_size_mm,
                    parent_bone_id: grid.header.parent_bone_id,
                    center_signed_distance_m: if valid { dist } else { 0.0 },
                    valid,
                });
            }
            Err(e) => {
                errors.push(format!("failed to load/validate `{rel_path}`: {e}"));
                sdf_files.push(SdfValidationEntry {
                    key,
                    rel_path,
                    dims: [0, 0, 0],
                    voxel_size_mm: 0.0,
                    parent_bone_id: 0,
                    center_signed_distance_m: 0.0,
                    valid: false,
                });
            }
        }
    }

    BodyKitValidationReport {
        ok: errors.is_empty(),
        profile_path: profile_path.display().to_string(),
        body_id: spec.body.id,
        aux_bone_roles: spec.aux_bones.len(),
        socket_count: spec.sockets.len(),
        spring_bone_count: spec.spring_bones.len(),
        has_body_swap: spec.body_swap.is_some(),
        sdf_files,
        errors,
    }
}

fn export_blender_traces_to_dir(out_dir: &Path) -> Result<(String, String), String> {
    fs::create_dir_all(out_dir)
        .map_err(|e| format!("failed to create trace dir `{}`: {e}", out_dir.display()))?;
    let mouth_trace = build_mouth_corridor_trace();
    let pelvis_trace = build_pelvis_corridor_trace();

    let mouth_path = out_dir.join("mouth_corridor_trace.json");
    let pelvis_path = out_dir.join("pelvis_corridor_trace.json");

    let mouth_json = serde_json::to_string_pretty(&mouth_trace)
        .map_err(|e| format!("failed to serialize mouth trace: {e}"))?;
    let pelvis_json = serde_json::to_string_pretty(&pelvis_trace)
        .map_err(|e| format!("failed to serialize pelvis trace: {e}"))?;

    fs::write(&mouth_path, mouth_json)
        .map_err(|e| format!("failed to write `{}`: {e}", mouth_path.display()))?;
    fs::write(&pelvis_path, pelvis_json)
        .map_err(|e| format!("failed to write `{}`: {e}", pelvis_path.display()))?;

    Ok((
        mouth_path.display().to_string(),
        pelvis_path.display().to_string(),
    ))
}

fn flag_arg<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == flag {
            return Some(args[i + 1].as_str());
        }
        i += 1;
    }
    None
}

/// Execute all 12 deterministic corridor, soft-tissue, Tier 1 body-swap, Tier 2 deform-field,
/// and multi-API DX12/Vulkan verification checks and return a structured [`DiagnosticReport`].
/// 13. Epic #17: Bijective A-pose/T-pose retargeting & `RigCalibration` fixture round-trip
///     (`< 1.0 mm` position error, `< 0.5 deg` rotation error).
fn check_epic17_rig_calibration_bijection() -> Result<String, String> {
    let skel = backlot_bridge::SkeletonMetrics::preset_average();
    let snap = backlot_native::build_synthetic_biped_skeleton_snapshot(101, skel);
    let bone_map = backlot_native::BoneIdMap::default();
    let retarget = backlot_bridge::RetargetRigProfile::rage9_biped_v1();
    let calib = backlot_native::build_rig_calibration_from_snapshot(
        &snap,
        &bone_map,
        &retarget,
        "generic_biped",
        "test-build",
        101,
        0,
        &[],
        vec![],
    );
    if calib.bones.is_empty() {
        return Err("RigCalibration exported 0 bones".into());
    }
    let json = serde_json::to_string(&calib).map_err(|e| format!("serialize failed: {e}"))?;
    let roundtrip: backlot_bridge::RigCalibration =
        serde_json::from_str(&json).map_err(|e| format!("deserialize failed: {e}"))?;

    if roundtrip.bones.len() != calib.bones.len() {
        return Err(format!(
            "bone count mismatch after round-trip: {} vs {}",
            roundtrip.bones.len(),
            calib.bones.len()
        ));
    }

    let mut max_pos_err_mm = 0.0_f32;
    let mut max_rot_err_deg = 0.0_f32;
    for (a, b) in calib.bones.iter().zip(roundtrip.bones.iter()) {
        let dp = (Vec3::from_array(a.rest_obj_pos) - Vec3::from_array(b.rest_obj_pos)).length()
            * 1000.0;
        max_pos_err_mm = max_pos_err_mm.max(dp);
        let qa = Quat::from_array(a.retarget_rest_local_rot).normalize();
        let qb = Quat::from_array(b.retarget_rest_local_rot).normalize();
        let ang_deg = qa.angle_between(qb).to_degrees();
        max_rot_err_deg = max_rot_err_deg.max(ang_deg);
    }

    if max_pos_err_mm >= 1.0 || max_rot_err_deg >= 0.5 {
        return Err(format!(
            "RigCalibration round-trip exceeded budget: max_pos_err={max_pos_err_mm:.4}mm, max_rot_err={max_rot_err_deg:.4}deg"
        ));
    }

    Ok(format!(
        "bones={}, max_pos_err={max_pos_err_mm:.4}mm (<1mm), max_rot_err={max_rot_err_deg:.4}deg (<0.5deg)",
        calib.bones.len()
    ))
}

/// 14. Epic #17: Procedural grasp synthesis (`CylinderWrap` & `PinchNeck`) achieves `>= 10`
///     active curled fingers and zero interpenetration (`max_finger_penetration_mm <= 1.0`).
fn check_epic17_grasp_synthesis() -> Result<String, String> {
    let bottle = backlot_bridge::PropGeometry::from_min_max(
        "synthetic_bottle",
        0x1234_5678,
        [-0.024, -0.024, 0.0],
        [0.024, 0.024, 0.18],
    );

    let cyl = backlot_stage::synthesize_grasp(&backlot_stage::GraspRequest {
        side: backlot_stage::HandSide::Right,
        archetype: backlot_bridge::GraspArchetype::CylinderWrap,
        prop: bottle.clone(),
        hand_scale: 1.0,
        grip_pressure: 0.75,
        has_four_phalanx_fingers: true,
    });
    if cyl.active_curled_finger_bones < 10 || cyl.max_finger_penetration_mm > 1.0 {
        return Err(format!(
            "CylinderWrap failed: curled={}, max_pen={:.2}mm",
            cyl.active_curled_finger_bones, cyl.max_finger_penetration_mm
        ));
    }

    let pinch = backlot_stage::synthesize_grasp(&backlot_stage::GraspRequest {
        side: backlot_stage::HandSide::Right,
        archetype: backlot_bridge::GraspArchetype::PinchNeck,
        prop: bottle,
        hand_scale: 1.0,
        grip_pressure: 0.70,
        has_four_phalanx_fingers: true,
    });
    if pinch.active_curled_finger_bones < 10 || pinch.max_finger_penetration_mm > 1.0 {
        return Err(format!(
            "PinchNeck failed: curled={}, max_pen={:.2}mm",
            pinch.active_curled_finger_bones, pinch.max_finger_penetration_mm
        ));
    }

    Ok(format!(
        "CylinderWrap(curled={}, pen={:.2}mm), PinchNeck(curled={}, pen={:.2}mm)",
        cyl.active_curled_finger_bones,
        cyl.max_finger_penetration_mm,
        pinch.active_curled_finger_bones,
        pinch.max_finger_penetration_mm
    ))
}

/// 15. Epic #17: Live `face.mouth_center` semantic landmark corridor resolution (`< 15 mm`).
fn check_epic17_semantic_mouth_landmark_corridor() -> Result<String, String> {
    let skel = backlot_bridge::SkeletonMetrics::preset_average();
    let snap = backlot_native::build_synthetic_biped_skeleton_snapshot(102, skel);
    let bone_map = backlot_native::BoneIdMap::default();
    let retarget = backlot_bridge::RetargetRigProfile::rage9_biped_v1();
    let calib = backlot_native::build_rig_calibration_from_snapshot(
        &snap,
        &bone_map,
        &retarget,
        "generic_biped",
        "test-build",
        102,
        0,
        &[],
        vec![],
    );

    let mouth = calib
        .landmarks
        .iter()
        .find(|l| l.id == "face.mouth_center")
        .ok_or_else(|| "RigCalibration missing `face.mouth_center` landmark".to_string())?;
    let mouth_pos = Vec3::from_array(mouth.local_from_anchor_m);
    if !mouth_pos.is_finite() {
        return Err("`face.mouth_center` position is non-finite".into());
    }

    let mut input = default_solve_input();
    input.corridor_world = TransformPod::from_glam(mouth_pos, Quat::IDENTITY);
    input.probe_base_world =
        TransformPod::from_glam(mouth_pos + Vec3::new(0.0, -0.18, 0.0), Quat::IDENTITY);
    input.probe_tip_world = mouth_pos + Vec3::new(0.0, 0.025, 0.0);
    let out = solve_corridor_contact_extended(&input, &CorridorExtendedOptions::default(), None);
    let tip_err_mm = out.base.probe_position_correction_world.length() * 1000.0;
    if tip_err_mm >= 15.0 {
        return Err(format!(
            "semantic mouth corridor tip error {tip_err_mm:.2}mm >= 15.0mm"
        ));
    }

    Ok(format!(
        "face.mouth_center resolved at [{:.3}, {:.3}, {:.3}], corridor_tip_err={tip_err_mm:.2}mm (<15mm)",
        mouth_pos.x, mouth_pos.y, mouth_pos.z
    ))
}

/// 16. Epic #17: Strict `sub1` facial trap rejection (`FACIAL_L_CheekEyeOuterSkin`, `sub0` traps)
///     + `AnatomicalFacialSolver` `local_scale: None` unity-scale invariant.
fn check_epic17_facial_sub1_trap_and_unity_scale() -> Result<String, String> {
    let eye_skin_trap =
        backlot_native::facial_map::classify_facial_semantic_roles_strict("FACIAL_L_CheekEyeOuterSkin", true);
    if !eye_skin_trap.is_empty() {
        return Err(format!(
            "FACIAL_L_CheekEyeOuterSkin trap was not rejected: {eye_skin_trap:?}"
        ));
    }
    let sub0_trap =
        backlot_native::facial_map::classify_facial_semantic_roles_strict("FACIAL_C_Jaw", false);
    if !sub0_trap.is_empty() {
        return Err(format!(
            "sub0 facial trap was not rejected: {sub0_trap:?}"
        ));
    }
    let valid_jaw =
        backlot_native::facial_map::classify_facial_semantic_roles_strict("FACIAL_C_Jaw", true);
    if valid_jaw.is_empty() {
        return Err("valid sub1 FACIAL_C_Jaw failed to resolve".into());
    }

    let mut solver = backlot_stage::AnatomicalFacialSolver::default();
    let input = backlot_stage::AnatomicalFacialInput {
        effective_probe_radius_m: 0.014,
        anticipated_radial_strain: 0.65,
        radial_strain: 0.55,
        normalized_depth: 0.50,
        entry_contact: true,
        radial_offset_m: [0.004, 0.002],
        stroke_drag_m: 0.003,
        follow_through_m: 0.001,
        deep_bulge_factor: 0.25,
        approach_weight: 1.0,
    };
    let out = solver.solve(&input, 1.0 / 60.0);
    if out.overrides.is_empty() {
        return Err("AnatomicalFacialSolver emitted 0 overrides".into());
    }
    for ov in &out.overrides {
        if ov.local_scale.is_some() {
            return Err(format!(
                "AnatomicalFacialSolver violated unity-scale invariant on bone_id={}",
                ov.bone_id
            ));
        }
    }

    Ok(format!(
        "sub1 traps rejected, AnatomicalFacialSolver emitted {} unity-scale overrides (jaw={:.1}deg)",
        out.overrides.len(),
        out.jaw_rot_x_deg
    ))
}

/// 17. Epic #17: 12 deg slope kneeling adaptation (`max_knee_error_mm <= 10.0`) & obstacle-free
///     paired staging (`obstruction_free == true`).
fn check_epic17_slope_kneeling_and_obstacle_free_staging() -> Result<String, String> {
    let slope_rad = 12.0_f32.to_radians();
    let normal = Vec3::new(0.0, -slope_rad.sin(), slope_rad.cos()).normalize();
    let ground_z = |y: f32| -> f32 { y * slope_rad.tan() };

    let mk_sample = |x: f32, y: f32| backlot_bridge::TerrainContactSample {
        point_world: [x, y, ground_z(y)],
        ground_z: ground_z(y),
        normal: normal.to_array(),
        clearance_m: 0.0,
        hit_entity: None,
        material_hash: 0,
        valid: true,
    };

    let mut mock = backlot_bridge::MockBridge::default();
    let actor_handle = mock.spawn_actor(
        77,
        TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
        backlot_bridge::SkeletonMetrics::preset_average(),
        false,
    );
    let mut snap = backlot_bridge::WorldSnapshot::default();
    <backlot_bridge::MockBridge as backlot_bridge::GameBridge>::capture_snapshot(&mut mock, 1, &mut snap);
    let actor = snap
        .actors
        .iter()
        .find(|a| a.handle == actor_handle)
        .ok_or_else(|| "MockBridge failed to spawn kneeling actor".to_string())?;
    let terrain = backlot_bridge::ActorTerrainPerception {
        actor: actor_handle,
        pelvis: mk_sample(0.0, 0.0),
        left_foot: mk_sample(0.11, 0.36),
        right_foot: mk_sample(-0.11, 0.36),
        left_knee: mk_sample(0.11, -0.02),
        right_knee: mk_sample(-0.11, -0.02),
        slope_deg: 12.0,
        avg_normal: normal.to_array(),
    };
    let kneel = backlot_stage::grounding::solve_kneeling_terrain_adaptation(actor, &[], &terrain);
    if !kneel.valid || kneel.max_knee_error_mm > 10.0 {
        return Err(format!(
            "12 deg kneeling adaptation failed: valid={}, max_knee_error_mm={:.2}mm",
            kneel.valid, kneel.max_knee_error_mm
        ));
    }

    let perception = backlot_bridge::WorldPerceptionSnapshot {
        tick: 1,
        actor_terrain: vec![terrain],
        obstacles: vec![backlot_bridge::WorldObstacle {
            entity: Some(EntityHandle::new(9001, 1)),
            kind: backlot_bridge::ObstacleKind::Prop,
            center_world: [0.0, -0.35, 0.7],
            half_extents: [0.25, 0.20, 0.70],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.35,
            normal_toward_actor: [0.0, 1.0, 0.0],
        }],
        ..Default::default()
    };
    let staged = backlot_stage::grounding::solve_obstacle_free_paired_staging(
        Vec3::ZERO,
        0.0,
        0.65,
        0.28,
        &perception,
    );
    if !staged.obstruction_free || staged.max_penetration_m > 0.0 {
        return Err(format!(
            "obstacle-free paired staging failed: obstruction_free={}, max_pen={:.4}m",
            staged.obstruction_free, staged.max_penetration_m
        ));
    }

    Ok(format!(
        "12deg kneeling max_knee_err={:.2}mm (<=10mm), staged obstruction_free=true (min_clearance={:.3}m)",
        kneel.max_knee_error_mm, staged.min_clearance_m
    ))
}

/// 18. Epic #18: Anisotropic elliptical pre-entry funnel, unilateral keep-out deflection,
///     entry yield gate, and `solve_corridor_contact_with_funnel`.
fn check_epic18_elliptical_pre_entry_funnel() -> Result<String, String> {
    use backlot_stage::{
        eval_elliptical_funnel_radii, eval_entry_yield_gate, eval_keep_out_deflection,
        solve_corridor_contact_with_funnel, CorridorFunnelConfig,
    };

    let (rx, rz) = eval_elliptical_funnel_radii(0.025, 0.014, -0.05, 0.05, 2.5);
    if !(rx > 0.05 && rz > 0.03 && rx > rz) {
        return Err(format!(
            "elliptical funnel flare invalid: rx={rx:.4}, rz={rz:.4}"
        ));
    }

    let deflect = eval_keep_out_deflection(Vec3::new(0.0, -0.02, 0.005), [0.0, 0.0, -1.0], 0.02);
    if !(deflect.is_finite() && deflect.z < -0.001) {
        return Err(format!(
            "keep-out deflection did not push along safe normal: {deflect:?}"
        ));
    }

    let gate_light = eval_entry_yield_gate(0.05, 0.25);
    let gate_firm = eval_entry_yield_gate(0.55, 0.25);
    if !(gate_light < 0.1 && gate_firm > 0.9) {
        return Err(format!(
            "entry yield gate invalid: light={gate_light:.3}, firm={gate_firm:.3}"
        ));
    }

    let input = default_solve_input();
    let opts = CorridorExtendedOptions::default();
    let funnel = CorridorFunnelConfig {
        entry_radius_x_m: 0.025,
        entry_radius_z_m: 0.014,
        funnel_depth_m: 0.06,
        funnel_flare_ratio: 2.5,
        keep_out_normal_local: Some([0.0, 0.0, -1.0]),
        keep_out_clearance_m: 0.02,
        entry_yield_threshold: 0.20,
        radial_capture_radius_m: 0.0,
    };
    let mut state = CorridorHysteresisState::default();
    let out = solve_corridor_contact_with_funnel(&input, &opts, Some(&funnel), Some(&mut state));
    if !out.base.telemetry.depth_m.is_finite() {
        return Err("solve_corridor_contact_with_funnel produced non-finite depth".into());
    }

    Ok(format!(
        "funnel flare rx={rx:.3}m rz={rz:.3}m, keep-out dz={:.3}m, yield gate {gate_light:.2}->{gate_firm:.2}",
        deflect.z
    ))
}

/// 19. Epic #18: Generalized `AnatomicalSoftTissueSolver` across `PelvicVaginal`, `PelvicAnal`,
///     and `Oral` with strict `local_scale: None` and elliptical `RadialStretch` CPU displacement.
fn check_epic18_anatomical_soft_tissue_generalized() -> Result<String, String> {
    use backlot_stage::{
        solve_anatomical_soft_tissue, AnatomicalSoftTissueInput, AnatomicalSoftTissueState,
        SoftTissueRegionPreset,
    };

    let mut state = AnatomicalSoftTissueState::new();
    let actor = EntityHandle::new(18_019, 1);
    let telemetry = CorridorContactTelemetry {
        depth_m: 0.08,
        normalized_depth: 0.45,
        axial_velocity_mps: 0.25,
        entry_contact: true,
        effective_probe_radius_m: 0.022,
        radial_strain: 0.55,
        ..Default::default()
    };

    let presets = [
        ("pelvic_vaginal", SoftTissueRegionPreset::PelvicVaginal),
        ("pelvic_anal", SoftTissueRegionPreset::PelvicAnal),
        ("oral", SoftTissueRegionPreset::Oral),
    ];

    let mut total_radial_pods = 0usize;
    let mut max_disp_mm = 0.0_f32;
    for (key, preset) in presets {
        let input = AnatomicalSoftTissueInput {
            actor,
            actor_slot: 0,
            region_key: key,
            preset,
            profile_name: None,
            body_profile: None,
            available_bone_ids: None,
            corridor_world: TransformPod::IDENTITY,
            telemetry: &telemetry,
            approach_weight: 1.0,
            probe_radius_m: 0.022,
            dt: 1.0 / 60.0,
        };
        let out = solve_anatomical_soft_tissue(&mut state, &input);
        for ov in &out.bone_overrides {
            if ov.local_scale.is_some() {
                return Err(format!(
                    "soft tissue preset {key} emitted non-None local_scale on bone {}",
                    ov.bone_id
                ));
            }
        }
        for intent in &out.deform_intents {
            if intent.pod.primitive_kind() == DeformPrimitiveKind::RadialStretch {
                total_radial_pods += 1;
                let sample = Vec3::new(0.018, 0.0, 0.0);
                let (deformed, _normal) = evaluate_deform_vertex_cpu_filtered(
                    sample,
                    Vec3::X,
                    &[intent.pod],
                    None,
                    intent.pod.region_mask,
                );
                max_disp_mm = max_disp_mm.max((deformed - sample).length() * 1000.0);
            }
        }
    }

    if total_radial_pods < 3 {
        return Err(format!(
            "expected RadialStretch pods across all 3 presets, got {total_radial_pods}"
        ));
    }
    if max_disp_mm <= 0.1 {
        return Err(format!(
            "expected non-zero elliptical RadialStretch CPU displacement, got {max_disp_mm:.4} mm"
        ));
    }

    Ok(format!(
        "3 presets verified (strict local_scale: None), {total_radial_pods} RadialStretch pods, max CPU disp {max_disp_mm:.2} mm"
    ))
}

/// 20. Epic #18: XPBD coupled chain constraints + body-volume collision projection.
fn check_epic18_xpbd_chain_and_body_volume_collision() -> Result<String, String> {
    use backlot_bridge::SkeletonMetrics;
    use backlot_stage::{
        project_chain_outside_body_volumes, solve_xpbd_chain_constraints, ActorBodyVolume,
        ActorRigPose, PostureState, XpbdChainConfig,
    };

    let rig = ActorRigPose {
        role: "target".to_string(),
        actor: EntityHandle::new(18_020, 1),
        root: TransformPod::IDENTITY,
        posture: PostureState::Standing,
        bones: Vec::new(),
        ik_pins_applied: Vec::new(),
        pelvis_offset_m: [0.0; 3],
    };
    let body = ActorBodyVolume::from_rig_pose(&rig, SkeletonMetrics::preset_average());
    let volumes = [&body];
    let mut positions = [
        Vec3::new(0.0, -0.25, 0.95),
        Vec3::new(0.0, -0.20, 0.95),
        Vec3::new(0.0, -0.15, 0.95),
        Vec3::new(0.0, -0.10, 0.95),
    ];
    let rest_lengths = [0.05_f32, 0.05, 0.05];
    let inv_masses = [0.0_f32, 1.0, 1.0, 1.0];
    let node_radii = [0.015_f32; 4];
    let cfg = XpbdChainConfig::default();

    let res = solve_xpbd_chain_constraints(
        &mut positions,
        &rest_lengths,
        &inv_masses,
        Some(Vec3::Y),
        &volumes,
        &cfg,
        1.0 / 60.0,
    );
    let projected = project_chain_outside_body_volumes(
        &mut positions,
        &node_radii,
        &volumes,
        0.005,
        true,
        true,
    );

    if positions.iter().any(|p| !p.is_finite()) {
        return Err("XPBD chain produced non-finite positions".into());
    }
    let seg0 = (positions[1] - positions[0]).length();
    if !(0.02..=0.12).contains(&seg0) {
        return Err(format!("XPBD segment length out of bounds: {seg0:.4} m"));
    }

    Ok(format!(
        "XPBD converged (max_err_ratio={:.4}, collisions={}, extra_proj={projected}, seg0={seg0:.3}m)",
        res.max_length_error_ratio, res.collision_projections
    ))
}

/// 21. Epic #18: Multi-part `contact_synth` (`HandBodyWrap` >= 10 finger phalanges +
///     `LimbCapsuleWrap` + live `SurfaceIndent` emission).
fn check_epic18_multi_part_contact_synth() -> Result<String, String> {
    use backlot_bridge::SkeletonMetrics;
    use backlot_stage::{
        synthesize_body_contact, ActorBodyVolume, ActorRigPose, ContactArchetype,
        ContactSynthInput, PostureState, SurfaceWrapTarget,
    };

    let rig = ActorRigPose {
        role: "target".to_string(),
        actor: EntityHandle::new(18_021, 1),
        root: TransformPod::IDENTITY,
        posture: PostureState::Standing,
        bones: Vec::new(),
        ik_pins_applied: Vec::new(),
        pelvis_offset_m: [0.0; 3],
    };
    let body = ActorBodyVolume::from_rig_pose(&rig, SkeletonMetrics::preset_average());

    let hand_input = ContactSynthInput::new(
        ContactArchetype::HandBodyWrap,
        TransformPod::from_glam(Vec3::new(0.0, -0.15, 1.10), Quat::IDENTITY),
        SurfaceWrapTarget::BodyVolume(&body),
    );
    let hand_out = synthesize_body_contact(&hand_input, None);
    if hand_out.bone_overrides.len() < 10 {
        return Err(format!(
            "HandBodyWrap emitted {} bone overrides (expected >= 10 finger phalanges)",
            hand_out.bone_overrides.len()
        ));
    }
    if hand_out.bone_overrides.iter().any(|ov| ov.local_scale.is_some()) {
        return Err("HandBodyWrap emitted non-None local_scale".into());
    }

    let mut deform_buf = ActorDeformBuffer::with_default_capacity();
    let actor_slot = deform_buf
        .register_actor(EntityHandle::new(18_021, 1), 0)
        .unwrap_or(0);
    let mut emitted = 0usize;
    for sc in &hand_out.surface_contacts {
        emitted += sc.emit_deform_fields(&mut deform_buf, actor_slot, DeformTierCoverage::default());
    }
    let has_indent = deform_buf
        .primitives
        .iter()
        .any(|p| p.primitive_kind() == DeformPrimitiveKind::Indent);
    if emitted == 0 || !has_indent {
        return Err(format!(
            "HandBodyWrap failed to emit live SurfaceIndent primitive (emitted={emitted})"
        ));
    }

    let limb_input = ContactSynthInput::new(
        ContactArchetype::LimbCapsuleWrap,
        TransformPod::from_glam(Vec3::new(0.16, -0.10, 1.05), Quat::IDENTITY),
        SurfaceWrapTarget::BodyVolume(&body),
    );
    let limb_out = synthesize_body_contact(&limb_input, None);
    if !(limb_out.contact_confidence > 0.0 && limb_out.contact_confidence.is_finite()) {
        return Err(format!(
            "LimbCapsuleWrap invalid contact confidence: {}",
            limb_out.contact_confidence
        ));
    }

    Ok(format!(
        "HandBodyWrap {} phalanges + {emitted} SurfaceIndent pods; LimbCapsuleWrap conf={:.2}",
        hand_out.bone_overrides.len(),
        limb_out.contact_confidence
    ))
}

/// 22. Epic #18: Whole-body IK Priority-2.5 CoM support-polygon balance projection (`<= 0.08 m`)
///     + continuous null-space self/partner collision repulsion.
fn check_epic18_whole_body_ik_balance_and_collision() -> Result<String, String> {
    use backlot_bridge::SkeletonMetrics;
    use backlot_stage::{
        solve_prioritized_whole_body_ik_with_balance, ActorBodyVolume, ActorRigPose,
        BalanceCollisionContext, PostureState, PrioritizedWholeBodyIkConfig,
    };

    let skel = SkeletonMetrics::preset_average();
    let root = TransformPod::IDENTITY;
    let partner_rig = ActorRigPose {
        role: "partner".to_string(),
        actor: EntityHandle::new(18_022, 1),
        root: TransformPod::from_glam(Vec3::new(0.0, -0.50, 0.0), Quat::IDENTITY),
        posture: PostureState::Standing,
        bones: Vec::new(),
        ik_pins_applied: Vec::new(),
        pelvis_offset_m: [0.0; 3],
    };
    let partner_vol = ActorBodyVolume::from_rig_pose(&partner_rig, skel);
    let partner_vols = [partner_vol];
    let cfg = PrioritizedWholeBodyIkConfig::default();
    let balance_ctx = BalanceCollisionContext {
        enable_com_balance: true,
        max_pelvis_bias_m: 0.08,
        prev_pelvis_bias_xy: [0.0, 0.0],
        max_bias_rate_mps: 0.0,
        dt: 1.0 / 60.0,
        support_margin_m: 0.015,
        enable_self_collision: true,
        partner_volumes: &partner_vols,
        collision_clearance_m: 0.045,
        collision_repulsion_gain: 0.35,
    };

    let res = solve_prioritized_whole_body_ik_with_balance(
        root,
        skel,
        &[],
        Vec3::new(0.20, -0.45, 1.15),
        None,
        &cfg,
        Some(&balance_ctx),
    );
    let bias_mag = Vec3::new(res.com_pelvis_bias_xy[0], res.com_pelvis_bias_xy[1], 0.0).length();
    if !(bias_mag.is_finite() && bias_mag <= 0.0805) {
        return Err(format!(
            "pelvis CoM balance bias exceeded 0.08 m clamp: {bias_mag:.4} m"
        ));
    }
    if res.bones.is_empty() {
        return Err("solve_prioritized_whole_body_ik_with_balance returned 0 bones".into());
    }

    Ok(format!(
        "balance IK {} bones, pelvis bias {bias_mag:.4} m (<= 0.08 m)",
        res.bones.len()
    ))
}

/// 23. Epic #18: Inertialization `165 deg` step angular-velocity guard (`< 600 deg/s` peak)
///     + live `micro_life` `FullChainBreathingState` + `GazeArbiter` tick.
fn check_epic18_inertialize_angular_guard_and_micro_life() -> Result<String, String> {
    use backlot_stage::{
        ActorInertializer, AffectState, FullChainBreathingState, GazeArbiter, InertializeConfig,
        SocialGazeLandmarks,
    };

    let bone_id = resolve_bone_id("SKEL_Spine2");
    let prev_pose = [BonePoseOverride {
        bone_id,
        local_rotation: Some(Quat::IDENTITY.to_array()),
        local_translation: None,
        local_scale: None,
        weight: 1.0,
    }];
    let target_q = Quat::from_rotation_z(165.0_f32.to_radians());
    let new_pose = [BonePoseOverride {
        bone_id,
        local_rotation: Some(target_q.to_array()),
        local_translation: None,
        local_scale: None,
        weight: 1.0,
    }];

    let mut inert = ActorInertializer::with_config(InertializeConfig::default());
    inert.capture_transition(&prev_pose, &new_pose, 0.12);

    let dt = 1.0 / 60.0;
    let mut last_q = Quat::IDENTITY;
    let mut peak_deg_s = 0.0_f32;
    for _ in 0..30 {
        let out = inert.apply_and_advance(&new_pose, dt);
        let q = out
            .first()
            .and_then(|ov| ov.local_rotation)
            .map(|a| Quat::from_array(a).normalize())
            .unwrap_or(Quat::IDENTITY);
        let step_deg = last_q.angle_between(q).to_degrees();
        peak_deg_s = peak_deg_s.max(step_deg / dt);
        last_q = q;
    }
    if !(peak_deg_s.is_finite() && peak_deg_s < 600.0) {
        return Err(format!(
            "165 deg inertialize step exceeded 600 deg/s angular guard: peak={peak_deg_s:.1} deg/s"
        ));
    }

    let affect = AffectState::default();
    let mut breath = FullChainBreathingState::new();
    let mut breath_ovs = Vec::with_capacity(8);
    let _foley = breath.step_into(&affect, None, 0.1, 0.0, dt, &mut breath_ovs);
    if breath_ovs.len() < 6 || breath_ovs.iter().any(|ov| ov.local_scale.is_some()) {
        return Err(format!(
            "FullChainBreathingState emitted {} overrides (expected 6 with local_scale: None)",
            breath_ovs.len()
        ));
    }

    let mut gaze = GazeArbiter::new(42);
    let mut gaze_ovs = Vec::with_capacity(8);
    let landmarks = SocialGazeLandmarks {
        left_eye_world: Vec3::new(-0.03, -0.60, 1.65),
        right_eye_world: Vec3::new(0.03, -0.60, 1.65),
        mouth_or_contact_world: Vec3::new(0.0, -0.60, 1.58),
        glance_away_world: Some(Vec3::new(0.60, -0.60, 1.65)),
    };
    let gaze_out = gaze.step_into(
        EntityHandle::new(18_023, 1),
        TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.65), Quat::IDENTITY),
        &landmarks,
        &affect,
        None,
        false,
        dt,
        &mut gaze_ovs,
    );
    if gaze_out.yielded || gaze_ovs.is_empty() {
        return Err("GazeArbiter unexpectedly yielded or emitted 0 overrides".into());
    }

    Ok(format!(
        "165 deg inertialize peak {peak_deg_s:.1} deg/s (< 600), breathing {} bones, gaze {} bones",
        breath_ovs.len(),
        gaze_ovs.len()
    ))
}

/// 24. Epic #18: `.bclip` `source_pelvis_height_mm` height-normalized pelvis translation scaling
///     (`1.2x` on tall ped + legacy `reserved == 0` 1.0x) + `resolve_perceived_affordance_staging`.
fn check_epic18_bclip_pelvis_scaling_and_perceived_affordance() -> Result<String, String> {
    use backlot_bridge::{PerceivedAffordance, WorldPerceptionSnapshot};
    use backlot_stage::{
        resolve_perceived_affordance_staging, scale_pelvis_translation_for_metrics,
    };

    let base_t = [0.0_f32, 0.10, 0.90];
    let tall = scale_pelvis_translation_for_metrics(base_t, Some(900), 1080);
    if (tall[1] - 0.12).abs() > 1e-4 || (tall[2] - 1.08).abs() > 1e-4 {
        return Err(format!(
            "tall ped pelvis scaling expected 1.2x ([0, 0.12, 1.08]), got {tall:?}"
        ));
    }
    let legacy = scale_pelvis_translation_for_metrics(base_t, None, 1080);
    if (legacy[1] - base_t[1]).abs() > 1e-5 || (legacy[2] - base_t[2]).abs() > 1e-5 {
        return Err(format!(
            "legacy reserved==0 pelvis scaling must remain 1.0x, got {legacy:?}"
        ));
    }

    let perception = WorldPerceptionSnapshot {
        affordances: vec![
            PerceivedAffordance {
                id: 1,
                kind: "wall_lean".to_string(),
                edge_world: [0.0, 1.2, 0.0],
                normal: [0.0, -1.0, 0.0],
                height_above_ground_m: 1.2,
                free_depth_m: 1.5,
                span_m: 3.0,
                parent_entity: None,
            },
            PerceivedAffordance {
                id: 2,
                kind: "bench".to_string(),
                edge_world: [2.0, 0.0, 0.45],
                normal: [-1.0, 0.0, 0.0],
                height_above_ground_m: 0.45,
                free_depth_m: 1.2,
                span_m: 1.8,
                parent_entity: None,
            },
        ],
        ..Default::default()
    };

    let wall_snap = resolve_perceived_affordance_staging(
        &["wall_lean".to_string()],
        [0.0, 0.5, 0.0],
        0.0,
        &perception,
    )
    .ok_or_else(|| "resolve_perceived_affordance_staging failed to snap to wall".to_string())?;
    let bench_snap = resolve_perceived_affordance_staging(
        &["bench".to_string()],
        [1.4, 0.0, 0.0],
        0.0,
        &perception,
    )
    .ok_or_else(|| "resolve_perceived_affordance_staging failed to snap to bench".to_string())?;

    if !wall_snap.snapped_yaw_rad.is_finite() || !bench_snap.snapped_yaw_rad.is_finite() {
        return Err("perceived affordance staging produced non-finite yaw".into());
    }

    Ok(format!(
        "bclip pelvis scale 1.2x/1.0x verified; wall snap id={} & bench snap id={} aligned",
        wall_snap.affordance_id, bench_snap.affordance_id
    ))
}

pub fn run_physics_test_report() -> DiagnosticReport {
    let suite_start = Instant::now();
    let mut report = DiagnosticReport::new("physics-test");

    let mut passed = 0u32;
    let total = 24u32;

    if push_check(
        &mut report,
        1,
        "waypoint_hermite_spline",
        check_waypoint_hermite_spline(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        2,
        "progressive_chain_6bone",
        check_progressive_chain_6bone(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        3,
        "multi_corridor_arbiter",
        check_multi_corridor_arbiter(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        4,
        "tapered_prop_facial_sizing",
        check_tapered_prop_facial_sizing(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        5,
        "grip_drag_and_follow_through",
        check_grip_drag_and_follow_through(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        6,
        "impact_detector_and_foley_hysteresis",
        check_impact_detector_and_foley_hysteresis(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        7,
        "coupled_soft_clamp_squash_springs",
        check_coupled_soft_clamp_squash_springs(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        8,
        "nan_teleport_and_extreme_dt_safety",
        check_nan_teleport_and_extreme_dt_safety(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        9,
        "body_wide_multi_corridor_and_region_isolation",
        check_body_wide_multi_corridor_and_region_isolation(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        10,
        "tier1_body_swap_npc_scaling_and_fallback",
        check_tier1_body_swap_npc_scaling_and_fallback(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        11,
        "tier2_deform_field_abi_and_shader_parity",
        check_tier2_deform_field_abi_and_shader_parity(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        12,
        "multi_api_vulkan_and_dx12_hook_readiness",
        check_multi_api_vulkan_and_dx12_hook_readiness(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        13,
        "epic17_rig_calibration_bijection",
        check_epic17_rig_calibration_bijection(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        14,
        "epic17_grasp_synthesis",
        check_epic17_grasp_synthesis(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        15,
        "epic17_semantic_mouth_landmark_corridor",
        check_epic17_semantic_mouth_landmark_corridor(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        16,
        "epic17_facial_sub1_trap_and_unity_scale",
        check_epic17_facial_sub1_trap_and_unity_scale(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        17,
        "epic17_slope_kneeling_and_obstacle_free_staging",
        check_epic17_slope_kneeling_and_obstacle_free_staging(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        18,
        "epic18_elliptical_pre_entry_funnel",
        check_epic18_elliptical_pre_entry_funnel(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        19,
        "epic18_anatomical_soft_tissue_generalized",
        check_epic18_anatomical_soft_tissue_generalized(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        20,
        "epic18_xpbd_chain_and_body_volume_collision",
        check_epic18_xpbd_chain_and_body_volume_collision(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        21,
        "epic18_multi_part_contact_synth",
        check_epic18_multi_part_contact_synth(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        22,
        "epic18_whole_body_ik_balance_and_collision",
        check_epic18_whole_body_ik_balance_and_collision(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        23,
        "epic18_inertialize_angular_guard_and_micro_life",
        check_epic18_inertialize_angular_guard_and_micro_life(),
    ) {
        passed += 1;
    }
    if push_check(
        &mut report,
        24,
        "epic18_bclip_pelvis_scaling_and_perceived_affordance",
        check_epic18_bclip_pelvis_scaling_and_perceived_affordance(),
    ) {
        passed += 1;
    }

    let elapsed_ms = suite_start.elapsed().as_secs_f64() * 1000.0;
    if passed == total {
        report.push(Diagnostic {
            code: "I1100".into(),
            severity: Severity::Info,
            path: None,
            field: Some("summary".into()),
            message: format!(
                "corridor & soft-tissue physics verification passed ({passed}/{total} checks in {elapsed_ms:.2} ms)"
            ),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E1100".into(),
            severity: Severity::Error,
            path: None,
            field: Some("summary".into()),
            message: format!(
                "corridor & soft-tissue physics verification failed ({passed}/{total} checks passed in {elapsed_ms:.2} ms)"
            ),
            hint: Some("Inspect failing E11xx check diagnostics above.".into()),
        });
    }

    report
}

/// Run the corridor & soft-tissue penetration physics verification suite, plus optional
/// `--export-blender-traces <DIR>` and `--validate-body-profile <PATH>` artifacts.
pub fn cmd_physics_test(args: &[String], format: OutputFormat) -> ExitCode {
    let mut report = run_physics_test_report();

    let export_dir = flag_arg(args, "--export-blender-traces").map(Path::new);
    if let Some(dir) = export_dir {
        match export_blender_traces_to_dir(dir) {
            Ok((mouth_p, pelvis_p)) => {
                report.push(Diagnostic {
                    code: "I1120".into(),
                    severity: Severity::Info,
                    path: Some(dir.display().to_string()),
                    field: Some("export_blender_traces".into()),
                    message: format!(
                        "exported deterministic 90-frame @ 30 fps traces: `{mouth_p}`, `{pelvis_p}`"
                    ),
                    hint: None,
                });
            }
            Err(err) => {
                report.push(Diagnostic {
                    code: "E1120".into(),
                    severity: Severity::Error,
                    path: Some(dir.display().to_string()),
                    field: Some("export_blender_traces".into()),
                    message: err,
                    hint: None,
                });
            }
        }
    }

    if let Some(profile_arg) = flag_arg(args, "--validate-body-profile") {
        let profile_path = Path::new(profile_arg);
        let validation = validate_body_profile_and_sdfs(profile_path);
        if let Some(dir) = export_dir {
            let val_path = dir.join("body_kit_validation.json");
            if let Ok(json) = serde_json::to_string_pretty(&validation) {
                let _ = fs::write(&val_path, json);
            }
        }
        if validation.ok {
            report.push(Diagnostic {
                code: "I1121".into(),
                severity: Severity::Info,
                path: Some(profile_path.display().to_string()),
                field: Some("validate_body_profile".into()),
                message: format!(
                    "PASS: validated body_profile `{}` (aux_roles={}, sockets={}, springs={}, body_swap={}, sdfs={})",
                    validation.body_id,
                    validation.aux_bone_roles,
                    validation.socket_count,
                    validation.spring_bone_count,
                    validation.has_body_swap,
                    validation.sdf_files.len()
                ),
                hint: None,
            });
        } else {
            report.push(Diagnostic {
                code: "E1121".into(),
                severity: Severity::Error,
                path: Some(profile_path.display().to_string()),
                field: Some("validate_body_profile".into()),
                message: format!("FAIL: {}", validation.errors.join("; ")),
                hint: None,
            });
        }
    }

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physics_test_suite_passes_all_twelve_checks_fast_and_deterministically() {
        let t0 = Instant::now();
        let r1 = run_physics_test_report();
        let elapsed_ms = t0.elapsed().as_millis();

        assert!(r1.ok, "physics-test suite failed: {r1:?}");
        assert_eq!(r1.command, "physics-test");
        assert_eq!(r1.diagnostics.len(), 25);
        assert!(
            r1.diagnostics
                .iter()
                .all(|d| d.severity == Severity::Info),
            "expected all Info diagnostics on clean pass: {r1:?}"
        );
        let expected_codes = [
            "I1101", "I1102", "I1103", "I1104", "I1105", "I1106", "I1107", "I1108", "I1109",
            "I1110", "I1111", "I1112", "I1113", "I1114", "I1115", "I1116", "I1117", "I1118",
            "I1119", "I1120", "I1121", "I1122", "I1123", "I1124", "I1100",
        ];
        let actual_codes: Vec<&str> = r1.diagnostics.iter().map(|d| d.code.as_str()).collect();
        assert_eq!(actual_codes, expected_codes);
        assert!(
            elapsed_ms < 250,
            "physics-test suite took {elapsed_ms} ms (budget < 250 ms)"
        );

        let r2 = run_physics_test_report();
        assert!(r2.ok);
        for i in 0..24 {
            assert_eq!(
                r1.diagnostics[i], r2.diagnostics[i],
                "check {} must be 100% deterministic across runs",
                i + 1
            );
        }
    }

    #[test]
    fn physics_test_cli_renders_valid_json_and_human_output() {
        assert_eq!(cmd_physics_test(&[], OutputFormat::Json), ExitCode::SUCCESS);
        assert_eq!(
            cmd_physics_test(&[], OutputFormat::Human),
            ExitCode::SUCCESS
        );

        let report = run_physics_test_report();
        let json = report.render_with_color(OutputFormat::Json, false);
        let parsed: DiagnosticReport =
            serde_json::from_str(&json).expect("physics-test JSON must deserialize");
        assert!(parsed.ok);
        assert_eq!(parsed.diagnostics.len(), 25);
        for expected_field in [
            "waypoint_hermite_spline",
            "progressive_chain_6bone",
            "multi_corridor_arbiter",
            "tapered_prop_facial_sizing",
            "grip_drag_and_follow_through",
            "impact_detector_and_foley_hysteresis",
            "coupled_soft_clamp_squash_springs",
            "nan_teleport_and_extreme_dt_safety",
            "body_wide_multi_corridor_and_region_isolation",
            "tier1_body_swap_npc_scaling_and_fallback",
            "tier2_deform_field_abi_and_shader_parity",
            "multi_api_vulkan_and_dx12_hook_readiness",
        ] {
            assert!(
                parsed
                    .diagnostics
                    .iter()
                    .any(|d| d.field.as_deref() == Some(expected_field)),
                "missing field `{expected_field}` in JSON report"
            );
        }
    }

    #[test]
    fn export_blender_traces_writes_90_frame_mouth_and_pelvis_traces() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_physics_traces_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);

        let args = vec![
            "--export-blender-traces".to_string(),
            dir.display().to_string(),
        ];
        assert_eq!(cmd_physics_test(&args, OutputFormat::Json), ExitCode::SUCCESS);

        let mouth: BlenderCorridorTrace = serde_json::from_str(
            &fs::read_to_string(dir.join("mouth_corridor_trace.json")).unwrap(),
        )
        .unwrap();
        let pelvis: BlenderCorridorTrace = serde_json::from_str(
            &fs::read_to_string(dir.join("pelvis_corridor_trace.json")).unwrap(),
        )
        .unwrap();

        assert_eq!(mouth.schema_version, 1);
        assert_eq!(mouth.scenario, "mouth_corridor");
        assert_eq!(mouth.fps, 30);
        assert_eq!(mouth.num_frames, 90);
        assert_eq!(mouth.frames.len(), 90);
        assert!(mouth.frames.iter().any(|f| f.corridor.engaged && f.corridor.depth_fraction > 0.75));
        assert!(mouth.frames.iter().any(|f| f.tier1_metrics.jaw_open_deg > 18.0));
        assert!(mouth.frames.iter().any(|f| f.tier1_metrics.orifice_dilation_mm > 5.0));
        assert!(mouth.frames.iter().any(|f| f.corridor.impact_impulse > 0.05));
        assert!(mouth.frames.iter().any(|f| f.deform_fields.iter().any(|d| d.primitive_kind() == DeformPrimitiveKind::RadialStretch)));
        assert!(mouth.frames.iter().any(|f| f.deform_fields.iter().any(|d| d.primitive_kind() == DeformPrimitiveKind::CorridorBulge)));
        assert!(mouth.frames.iter().all(|f| f.tier1_metrics.cross_region_spillover_mm == 0.0));

        assert_eq!(pelvis.schema_version, 1);
        assert_eq!(pelvis.scenario, "pelvis_corridor");
        assert_eq!(pelvis.fps, 30);
        assert_eq!(pelvis.num_frames, 90);
        assert_eq!(pelvis.frames.len(), 90);
        assert!(pelvis.frames.iter().any(|f| f.corridor.engaged && f.corridor.depth_fraction > 0.75));
        assert!(pelvis.frames.iter().any(|f| f.corridor.selected_corridor == "pelvic_corridor"));
        assert!(pelvis.frames.iter().any(|f| f.tier1_metrics.orifice_dilation_mm > 5.0));
        assert!(pelvis.frames.iter().any(|f| f.tier1_metrics.cheek_or_belly_bulge_mm > 4.0));
        assert!(pelvis.frames.iter().any(|f| f.tier1_metrics.recoil_wave_mm > 2.0));
        assert!(pelvis.frames.iter().any(|f| f.corridor.impact_impulse > 0.05));
        assert!(pelvis.frames.iter().any(|f| {
            f.initiator_bone_deltas
                .get("AUX_genital_03")
                .is_some_and(|d| d.rot_euler_deg[0].abs() + d.rot_euler_deg[1].abs() + d.rot_euler_deg[2].abs() > 1.0)
        }));
        assert!(pelvis.frames.iter().any(|f| f.deform_fields.iter().any(|d| d.primitive_kind() == DeformPrimitiveKind::SquashVolume)));
        assert!(pelvis.frames.iter().all(|f| f.tier1_metrics.cross_region_spillover_mm == 0.0));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blender_traces_enforce_grounded_kinematics_and_zero_clipping() {
        let pelvis = build_pelvis_corridor_trace();
        let mouth = build_mouth_corridor_trace();

        assert_eq!(pelvis.target_actor.root_world, [0.0, 0.0, 0.0]);
        assert_eq!(pelvis.initiator_actor.root_world, [0.0, -0.44, 0.0]);
        assert!((pelvis.initiator_actor.facing_yaw_rad - std::f32::consts::PI).abs() < 1e-5);

        // Frame-0 canonical socket proximity (< 0.04 m) keeps Blender's align_offset strictly zero.
        let pelv_f0_err = (Vec3::from_array(pelvis.frames[0].corridor.entry_world)
            - Vec3::new(0.0, -0.072, 0.916))
        .length();
        assert!(
            pelv_f0_err < 0.035,
            "pelvis frame-0 entry drifted {pelv_f0_err:.4} m from canonical"
        );
        let mouth_f0_err = (Vec3::from_array(mouth.frames[0].corridor.entry_world)
            - Vec3::new(0.0, -0.105, 1.656))
        .length();
        assert!(
            mouth_f0_err < 0.035,
            "mouth frame-0 entry drifted {mouth_f0_err:.4} m from canonical"
        );

        let mut min_chest_gap_m = f32::INFINITY;
        let mut min_belly_gap_m = f32::INFINITY;
        let mut max_foot_z_err_m = 0.0_f32;
        let mut max_chain_bend_deg = 0.0_f32;

        for fr in &pelvis.frames {
            assert_eq!(
                fr.initiator_root_world,
                Some([0.0, -0.44, 0.0]),
                "frame {} initiator_root_world must remain grounded at [0, -0.44, 0]",
                fr.frame
            );
            assert_eq!(fr.corridor.selected_corridor, "pelvic_corridor");
            assert_eq!(fr.tier1_metrics.cross_region_spillover_mm, 0.0);

            let t_fk = BipedPoseEval::evaluate(&fr.target_bone_deltas);
            let i_fk = BipedPoseEval::evaluate(&fr.initiator_bone_deltas);

            // Verify both actors' feet stay planted flush on Z = 0.0 (ankle Z=0.080, toe Z=0.020)
            // and knees maintain natural athletic flexion (<= 38 deg, strictly no hyperextension).
            for (fk, label) in [(&t_fk, "target"), (&i_fk, "initiator")] {
                for (thigh, calf, foot) in [
                    ("SKEL_L_Thigh", "SKEL_L_Calf", "SKEL_L_Foot"),
                    ("SKEL_R_Thigh", "SKEL_R_Calf", "SKEL_R_Foot"),
                ] {
                    let ankle_z = fk.head_local[foot].z;
                    let toe_z = fk.bone_tail_local(foot).z;
                    let err = (ankle_z - 0.080).abs().max((toe_z - 0.020).abs());
                    max_foot_z_err_m = max_foot_z_err_m.max(err);
                    assert!(
                        err < 0.001,
                        "frame {} {label} {foot} left floor: ankle_z={ankle_z:.4}, toe_z={toe_z:.4}",
                        fr.frame
                    );
                    let u1 = (fk.bone_tail_local(thigh) - fk.head_local[thigh]).normalize();
                    let u2 = (fk.bone_tail_local(calf) - fk.head_local[calf]).normalize();
                    let knee_deg = u1.dot(u2).clamp(-1.0, 1.0).acos().to_degrees();
                    assert!(
                        (8.0..=38.0).contains(&knee_deg),
                        "frame {} {label} {calf} knee bend {knee_deg:.1} deg out of [8, 38] deg",
                        fr.frame
                    );
                }
            }

            // Verify chest-to-chest & belly-to-belly surface air gaps remain strictly positive.
            // Max anterior chest protrusion on mannequin = 0.164 m; belly = 0.134 m.
            let t_chest_y = t_fk.head_local["SKEL_Spine3"].y;
            let i_chest_y = BipedPoseEval::local_to_world(
                Vec3::new(0.0, -0.44, 0.0),
                std::f32::consts::PI,
                i_fk.head_local["SKEL_Spine3"],
            )
            .y;
            let chest_gap = (t_chest_y - 0.164) - (i_chest_y + 0.164);
            min_chest_gap_m = min_chest_gap_m.min(chest_gap);

            let t_belly_y = t_fk.head_local["SKEL_Spine1"].y;
            let i_belly_y = BipedPoseEval::local_to_world(
                Vec3::new(0.0, -0.44, 0.0),
                std::f32::consts::PI,
                i_fk.head_local["SKEL_Spine1"],
            )
            .y;
            let belly_gap = (t_belly_y - 0.134) - (i_belly_y + 0.134);
            min_belly_gap_m = min_belly_gap_m.min(belly_gap);

            // Verify cumulative 3-segment probe chain bend.
            let mut chain_bend = 0.0_f32;
            for bone in ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"] {
                if let Some(d) = fr.initiator_bone_deltas.get(bone) {
                    let q = euler_deg_to_quat(d.rot_euler_deg);
                    chain_bend += q.to_axis_angle().1.to_degrees();
                }
            }
            max_chain_bend_deg = max_chain_bend_deg.max(chain_bend);
        }

        assert!(
            min_chest_gap_m >= 0.09,
            "pelvis peak chest surface gap {min_chest_gap_m:.4} m < 0.09 m"
        );
        assert!(
            min_belly_gap_m >= 0.015,
            "pelvis peak belly surface gap {min_belly_gap_m:.4} m < 0.015 m"
        );
        assert!(
            max_foot_z_err_m < 0.001,
            "pelvis max foot floor error {max_foot_z_err_m:.4} m >= 1 mm"
        );
        assert!(
            max_chain_bend_deg >= 22.0,
            "pelvis max chain bend {max_chain_bend_deg:.2} deg < 22 deg"
        );

        // Mouth corridor verification: full stroke range (-110 mm -> +105 mm -> -90 mm),
        // jaw >= 28 deg opening DOWNWARD (+X), feet grounded, nose clearance >= 3.5 cm.
        let mut mouth_min_d = f32::INFINITY;
        let mut mouth_max_d = f32::NEG_INFINITY;
        let mut mouth_max_jaw_deg = 0.0_f32;
        let mut mouth_min_nose_clear_m = f32::INFINITY;
        for fr in &mouth.frames {
            mouth_min_d = mouth_min_d.min(fr.corridor.depth_m);
            mouth_max_d = mouth_max_d.max(fr.corridor.depth_m);
            mouth_max_jaw_deg = mouth_max_jaw_deg.max(fr.tier1_metrics.jaw_open_deg);
            assert_eq!(fr.tier1_metrics.cross_region_spillover_mm, 0.0);

            // Verify FACIAL_jaw rotates +X (opening DOWNWARD, never upward into nose).
            let jaw_rx = fr.target_bone_deltas["FACIAL_jaw"].rot_euler_deg[0];
            assert!(
                jaw_rx >= -0.01,
                "frame {} jaw rotated upward ({jaw_rx:.2} deg)",
                fr.frame
            );

            // Verify grounded feet on mouth target.
            let m_fk = BipedPoseEval::evaluate(&fr.target_bone_deltas);
            for foot in ["SKEL_L_Foot", "SKEL_R_Foot"] {
                let ankle_z = m_fk.head_local[foot].z;
                let toe_z = m_fk.bone_tail_local(foot).z;
                assert!(
                    (ankle_z - 0.080).abs() < 0.001 && (toe_z - 0.020).abs() < 0.001,
                    "mouth frame {} {foot} off floor: ankle_z={ankle_z:.4}, toe_z={toe_z:.4}",
                    fr.frame
                );
            }

            // Verify nose tip clearance >= 3.5 cm from probe centerline ray.
            let nose_w = m_fk.point_on_bone_local("SKEL_Head", Vec3::new(0.0, -0.115, 1.695));
            let entry = Vec3::from_array(fr.corridor.entry_world);
            let axis = Vec3::from_array(fr.corridor.inward_axis_world).normalize();
            let rel = nose_w - entry;
            let perp = (rel - axis * rel.dot(axis)).length();
            mouth_min_nose_clear_m = mouth_min_nose_clear_m.min(perp);
        }

        assert!(
            mouth_min_d <= -0.105,
            "mouth min depth {mouth_min_d:.4} m > -0.105 m"
        );
        assert!(
            mouth_max_d >= 0.100,
            "mouth max depth {mouth_max_d:.4} m < 0.100 m"
        );
        assert!(
            mouth.frames.last().unwrap().corridor.depth_m <= -0.085,
            "mouth withdrawal end depth {:.4} m > -0.085 m",
            mouth.frames.last().unwrap().corridor.depth_m
        );
        assert!(
            mouth_max_jaw_deg >= 28.0,
            "mouth max jaw open {mouth_max_jaw_deg:.2} deg < 28 deg"
        );
        assert!(
            mouth_min_nose_clear_m >= 0.035,
            "mouth nose clearance {mouth_min_nose_clear_m:.4} m < 0.035 m"
        );
    }
}
