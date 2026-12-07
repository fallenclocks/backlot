//! End-to-end SceneRunner + MockBridge integration tests for Backlot's coupled N-actor
//! spatial constraint and biomechanical utility graph (`spatial_graph.rs`).

use std::collections::BTreeMap;
use std::f32::consts::PI;

use backlot_bridge::{
    bones::{
        SKEL_L_FINGER00, SKEL_L_FINGER10, SKEL_L_FINGER11, SKEL_L_FINGER12, SKEL_L_FOREARM,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_PELVIS, SKEL_R_THIGH,
    },
    hash_canonical_str, BodyBuild, BonePoseOverride, EntityHandle, GameBridge, LimbSlot,
    MockBridge, SceneCommand, SkeletonMetrics, StampedCommand, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    lint_manifest, parse_manifest_toml, ActorContextView, CoreMeter, LintSeverity, ManifestManager,
    RelMetric, ScenePhase, SceneRunner, WillingnessResult,
};
use glam::{EulerRot, Quat, Vec3};

#[derive(Debug)]
struct TestActorCtx;

impl ActorContextView for TestActorCtx {
    fn tick(&self) -> u64 {
        1
    }

    fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
        Some(0.6)
    }

    fn custom_meter(&self, _: EntityHandle, _: backlot_bridge::InternedId) -> Option<f32> {
        None
    }

    fn has_status_tag(&self, _: EntityHandle, _: backlot_bridge::InternedId) -> bool {
        false
    }

    fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
        0.5
    }

    fn evaluate_willingness(
        &self,
        _: EntityHandle,
        _: &[EntityHandle],
        _: &[backlot_bridge::InternedId],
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

#[test]
fn two_actor_extreme_height_and_build_mismatch_pre_ik_isolation_and_clean_teardown() {
    let manifest_toml = r#"
schema_version = 1

[pack]
id = "test.spatial-graph.mismatch"
name = "Spatial Graph Extreme Build Mismatch Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvic_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.105, -0.034]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.022
min_depth_m = 0.0
max_depth_m = 0.14
compliance = 0.15

[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
offset_local = [0.0, -0.072, -0.034]
rotation_deg = [18.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.026
min_depth_m = 0.0
max_depth_m = 0.14
compliance = 0.25

[[scenes]]
id = "mismatch_paired"
display_name = "Extreme Height Mismatch"
entry_node = "paired_loop"

[[scenes.roles]]
slot = "initiator"
required = true
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0

[[scenes.roles]]
slot = "target"
required = true
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0

[[scenes.nodes]]
id = "paired_loop"
duration_sec = 4.0
looping = true
posture_in = "standing"
posture_out = "standing"

  [scenes.nodes.contact_anchor]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_bone = "pelvic_probe"
  target_bone = "pelvic_corridor"
  max_cone_deg = 42.0
  min_depth_m = 0.0
  max_depth_m = 0.14

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@sg"
  anim_clip = "init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@sg"
  anim_clip = "targ"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
    let manifest = parse_manifest_toml(manifest_toml).expect("mismatch manifest parses");
    let lint_issues = lint_manifest(&manifest);
    assert!(
        lint_issues.iter().all(|i| i.severity != LintSeverity::Error),
        "mismatch manifest must lint cleanly: {lint_issues:?}"
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);

    // 6'5" Heavy initiator vs 5'0" Skinny target at 0.40 m separation + 0.06 m lateral X offset.
    let tall_heavy = SkeletonMetrics::preset_6ft5().with_body_build(BodyBuild::Heavy);
    let short_skinny = SkeletonMetrics::preset_5ft0().with_body_build(BodyBuild::Skinny);

    let h_init = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::new(0.06, 0.40, 0.0), Quat::IDENTITY),
        tall_heavy,
        false,
    );
    let h_targ = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::from_rotation_z(PI)),
        short_skinny,
        false,
    );

    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.spatial-graph.mismatch:mismatch_paired"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start mismatch scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let sg_clip_hash = hash_canonical_str("__backlot_spatial_graph:clip");

    let mut world = WorldSnapshot::with_capacity(2, 48, 2, 1);
    let mut cmds = Vec::new();
    let mut saw_sg_layer = false;
    let mut min_tall_pelvis_z = 0.0_f32;
    let mut tall_z_at_tick_60 = None;
    let mut tall_z_at_tick_180 = 0.0_f32;
    let mut pre_ik_isolated_verified = false;

    for tick in 1..=180_u64 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;

        if saw_sg_layer {
            let targ_snap = world
                .actors
                .iter()
                .find(|a| a.handle == h_targ)
                .expect("target actor in snapshot");
            let full_l_thigh = bone_tf(world.bones_for(targ_snap), SKEL_L_THIGH).rotation_quat();
            let pre_l_thigh =
                bone_tf(world.pre_ik_bones_for(targ_snap), SKEL_L_THIGH).rotation_quat();
            let rot_diff_deg = full_l_thigh.angle_between(pre_l_thigh).to_degrees();
            if rot_diff_deg > 1.0 {
                pre_ik_isolated_verified = true;
            }
        }

        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        assert!(
            matches!(runner.scene_phase(sid), Some(ScenePhase::Playing)),
            "scene must remain in Playing at tick {tick}"
        );

        for cmd in &cmds {
            match cmd {
                SceneCommand::SetPelvisOffset {
                    actor,
                    delta_world,
                    weight,
                } if *weight > 1e-4 => {
                    assert!(
                        delta_world[2] <= 1e-5,
                        "standing pelvis_delta_world.z must never lift ankles off ground at tick {tick}: {:?}",
                        delta_world
                    );
                    if *actor == h_init {
                        min_tall_pelvis_z = min_tall_pelvis_z.min(delta_world[2]);
                        if tick == 60 {
                            tall_z_at_tick_60 = Some(delta_world[2]);
                        }
                        if tick == 180 {
                            tall_z_at_tick_180 = delta_world[2];
                        }
                    }
                }
                SceneCommand::ApplyBonePoseOverrides {
                    clip_hash, weight, ..
                } if *clip_hash == sg_clip_hash && *weight > 1e-4 => {
                    saw_sg_layer = true;
                }
                _ => {}
            }
        }

        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    assert!(saw_sg_layer, "__backlot_spatial_graph:clip layer must emit");
    assert!(
        pre_ik_isolated_verified,
        "world.pre_ik_bones_for(target) must exclude __backlot_spatial_graph:clip closed-loop thigh overrides while world.bones_for(target) includes them"
    );
    assert!(
        min_tall_pelvis_z < -0.015,
        "tall 6'5\" initiator must crouch downward when paired with 5'0\" target, got min_z={min_tall_pelvis_z}"
    );
    let z60 = tall_z_at_tick_60.expect("SetPelvisOffset present at tick 60");
    assert!(
        (tall_z_at_tick_180 - z60).abs() < 0.02,
        "closed-loop pelvis offset must stay bounded without runaway drift between tick 60 ({z60}) and tick 180 ({tall_z_at_tick_180})"
    );

    // Clean teardown verification: abort must emit zeroing SetPelvisOffset & ApplyBonePoseOverrides.
    let mut stop_cmds = Vec::new();
    assert!(
        runner.abort_scene(&mut manager, sid, &mut stop_cmds),
        "abort mismatch scene"
    );

    let zeroed_pelvis_init = stop_cmds.iter().any(|c| {
        matches!(
            c,
            SceneCommand::SetPelvisOffset { actor, weight, .. } if *actor == h_init && *weight == 0.0
        )
    });
    let zeroed_sg_layer = stop_cmds.iter().any(|c| {
        matches!(
            c,
            SceneCommand::ApplyBonePoseOverrides { clip_hash, weight, .. }
                if *clip_hash == sg_clip_hash && *weight == 0.0
        )
    });
    assert!(zeroed_pelvis_init, "abort_scene must zero SetPelvisOffset");
    assert!(
        zeroed_sg_layer,
        "abort_scene must zero __backlot_spatial_graph:clip"
    );
}

#[test]
fn three_actor_simultaneous_vaginal_and_oral_with_free_hand_surface_wrap() {
    let manifest_toml = r#"
schema_version = 1

[pack]
id = "test.spatial-graph.three-actor"
name = "3-Actor Multi-Orifice + Free-Hand Surface Wrap Test"
version = "0.1.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvic_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.105, -0.034]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.022
min_depth_m = 0.0
max_depth_m = 0.14
compliance = 0.15

[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
offset_local = [0.0, -0.072, -0.034]
rotation_deg = [20.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.025
min_depth_m = 0.0
max_depth_m = 0.14
compliance = 0.25

[sockets.r_hand_probe]
parent_bone = "SKEL_R_Hand"
offset_local = [0.0, 0.0, 0.0]
kind = "point"
entry_radius_m = 0.018
compliance = 0.0

[sockets.oral_cavity]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.085, 0.0]
rotation_deg = [0.0, 0.0, 0.0]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.022
min_depth_m = 0.0
max_depth_m = 0.12
compliance = 0.20

[[scenes]]
id = "three_actor_coupled"
display_name = "Three Actor Coupled Multi-Orifice Scene"
entry_node = "coupled_loop"

[[scenes.roles]]
slot = "pelvic_partner"
required = true
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0

[[scenes.roles]]
slot = "center_target"
required = true
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0

[[scenes.roles]]
slot = "oral_partner"
required = true
allow_pelvis_compensation = true
max_knee_flex_deg = 48.0

[[scenes.nodes]]
id = "coupled_loop"
duration_sec = 4.0
looping = true
posture_in = "standing"
posture_out = "standing"

  [scenes.nodes.contact_anchor]
  source_role = "pelvic_partner"
  target_role = "center_target"
  kind = "corridor_align"
  source_bone = "pelvic_probe"
  target_bone = "pelvic_corridor"
  max_cone_deg = 42.0
  min_depth_m = 0.0
  max_depth_m = 0.14

  [[scenes.nodes.contact_anchors]]
  source_role = "oral_partner"
  target_role = "center_target"
  kind = "corridor_align"
  source_bone = "r_hand_probe"
  target_bone = "oral_cavity"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.12

  [[scenes.nodes.clips]]
  role = "pelvic_partner"
  anim_dict = "test@sg3"
  anim_clip = "pelvic_init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "center_target"
  anim_dict = "test@sg3"
  anim_clip = "center"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0

  [[scenes.nodes.clips]]
  role = "oral_partner"
  anim_dict = "test@sg3"
  anim_clip = "oral_init"
  bone_mask = "full"
  blend_in_sec = 0.0
  blend_out_sec = 0.0
"#;
    let manifest = parse_manifest_toml(manifest_toml).expect("3-actor manifest parses");
    let lint_issues = lint_manifest(&manifest);
    assert!(
        lint_issues.iter().all(|i| i.severity != LintSeverity::Error),
        "3-actor manifest must lint cleanly: {lint_issues:?}"
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(std::slice::from_ref(&manifest), &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut bridge = MockBridge::new(1.0 / 60.0);

    let avg = SkeletonMetrics::preset_average();
    let heavy = SkeletonMetrics::preset_heavy();

    // actor_a -> actor_b vaginal/pelvic corridor (`horiz_sep = 0.40 m < 0.52 m`).
    let actor_a = bridge.spawn_actor(
        10,
        TransformPod::from_glam(Vec3::new(0.0, 0.40, 0.0), Quat::IDENTITY),
        avg,
        false,
    );
    // actor_b (Heavy) receives both pelvic + oral corridors simultaneously.
    let actor_b = bridge.spawn_actor(
        11,
        TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::from_rotation_z(PI)),
        heavy,
        false,
    );
    // actor_c engages actor_b's oral corridor from the side (`+X`).
    let actor_c = bridge.spawn_actor(
        12,
        TransformPod::from_glam(
            Vec3::new(0.40, 0.05, 0.0),
            Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2),
        ),
        avg,
        false,
    );

    let mut roles = BTreeMap::new();
    roles.insert("pelvic_partner".into(), actor_a);
    roles.insert("center_target".into(), actor_b);
    roles.insert("oral_partner".into(), actor_c);
    let _sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.spatial-graph.three-actor:three_actor_coupled"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start 3-actor coupled scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    // Issue a non-procedural authored base pose override on actor_a's free left arm so
    // `SKEL_L_HAND` penetrates actor_b's Heavy chest/belly ellipsoid (> 2 mm) in pre_ik_bones,
    // and pitch actor_c's right arm forward near actor_b's head oral cavity.
    let authored_arm_clip = hash_canonical_str("authored_reach_base:clip");
    let arm_reach_rot = Quat::from_euler(
        EulerRot::ZXY,
        -18.0_f32.to_radians(),
        -46.0_f32.to_radians(),
        0.0,
    );
    let oral_r_arm_rot = Quat::from_euler(
        EulerRot::ZXY,
        15.0_f32.to_radians(),
        -88.0_f32.to_radians(),
        0.0,
    );
    let authored_cmds = [
        SceneCommand::ApplyBonePoseOverrides {
            actor: actor_a,
            clip_hash: authored_arm_clip,
            bone_mask: 0,
            additive: true,
            weight: 1.0,
            overrides: vec![
                BonePoseOverride {
                    bone_id: SKEL_L_UPPER_ARM,
                    local_translation: None,
                    local_rotation: Some(arm_reach_rot.to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: SKEL_L_FOREARM,
                    local_translation: None,
                    local_rotation: Some(
                        Quat::from_rotation_x(-6.0_f32.to_radians()).to_array(),
                    ),
                    local_scale: None,
                    weight: 1.0,
                },
            ],
        },
        SceneCommand::ApplyBonePoseOverrides {
            actor: actor_c,
            clip_hash: authored_arm_clip,
            bone_mask: 0,
            additive: true,
            weight: 1.0,
            overrides: vec![BonePoseOverride {
                bone_id: backlot_bridge::bones::SKEL_R_UPPER_ARM,
                local_translation: None,
                local_rotation: Some(oral_r_arm_rot.to_array()),
                local_scale: None,
                weight: 1.0,
            }],
        },
    ];
    bridge.execute_commands(0, &stamp(0, &authored_cmds));

    let sg_clip_hash = hash_canonical_str("__backlot_spatial_graph:clip");
    let sg_fingers_clip_hash = hash_canonical_str("__backlot_spatial_graph_fingers:clip");
    let facial_clip_hash = hash_canonical_str("__backlot_anatomical_facial:clip");

    let mut world = WorldSnapshot::with_capacity(3, 64, 4, 2);
    let mut cmds = Vec::new();
    let mut saw_actor_b_thigh_abd = false;
    let mut saw_actor_b_facial = false;
    let mut saw_actor_a_free_hand_pin = false;
    let mut saw_actor_a_fingers = false;
    let mut saw_actor_b_deform_fields = false;

    for tick in 1..=25_u64 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);

        for cmd in &cmds {
            match cmd {
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    weight,
                    overrides,
                    ..
                } if *weight > 1e-4 && *clip_hash == sg_clip_hash => {
                    for ov in overrides {
                        assert_ne!(
                            ov.bone_id, SKEL_PELVIS,
                            "__backlot_spatial_graph:clip must never rotate SKEL_PELVIS"
                        );
                        assert_eq!(ov.local_scale, None, "unity scale invariant violated");
                    }
                    if *actor == actor_b {
                        let has_l = overrides.iter().any(|o| o.bone_id == SKEL_L_THIGH);
                        let has_r = overrides.iter().any(|o| o.bone_id == SKEL_R_THIGH);
                        if has_l && has_r {
                            saw_actor_b_thigh_abd = true;
                        }
                    }
                }
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    weight,
                    overrides,
                    ..
                } if *actor == actor_b && *clip_hash == facial_clip_hash && *weight > 1e-4 => {
                    if !overrides.is_empty() {
                        saw_actor_b_facial = true;
                    }
                }
                SceneCommand::SetTwoBoneIkPin {
                    actor,
                    limb,
                    weight,
                    ..
                } if *actor == actor_a && *limb == LimbSlot::LeftHand && *weight > 1e-4 => {
                    saw_actor_a_free_hand_pin = true;
                }
                SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    weight,
                    overrides,
                    ..
                } if *actor == actor_a
                    && *clip_hash == sg_fingers_clip_hash
                    && *weight > 1e-4 =>
                {
                    assert_eq!(
                        overrides.len(),
                        15,
                        "free-hand curved wrap must emit 15 phalanx overrides"
                    );
                    assert!(overrides.iter().any(|o| o.bone_id == SKEL_L_FINGER00));
                    assert!(overrides.iter().any(|o| o.bone_id == SKEL_L_FINGER10));
                    assert!(overrides.iter().any(|o| o.bone_id == SKEL_L_FINGER11));
                    assert!(overrides.iter().any(|o| o.bone_id == SKEL_L_FINGER12));
                    assert!(overrides.iter().all(|o| o.local_scale.is_none()));
                    saw_actor_a_fingers = true;
                }
                _ => {}
            }
        }

        if !runner
            .active_deform_buffer()
            .primitives_for_actor(actor_b)
            .is_empty()
        {
            saw_actor_b_deform_fields = true;
        }

        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    assert!(
        saw_actor_b_thigh_abd,
        "center Heavy actor_b must receive bilateral SKEL_L_THIGH/SKEL_R_THIGH abduction from __backlot_spatial_graph:clip"
    );
    assert!(
        saw_actor_b_facial,
        "center actor_b must receive __backlot_anatomical_facial:clip for concurrent oral corridor"
    );
    assert!(
        saw_actor_a_free_hand_pin,
        "actor_a penetrating free SKEL_L_HAND must emit anti-clip SetTwoBoneIkPin"
    );
    assert!(
        saw_actor_a_fingers,
        "actor_a touching free left hand must emit 15-phalanx __backlot_spatial_graph_fingers:clip wrap"
    );
    assert!(
        saw_actor_b_deform_fields,
        "SceneRunner active_deform_buffer must contain non-empty DeformFieldPod primitives"
    );
}
