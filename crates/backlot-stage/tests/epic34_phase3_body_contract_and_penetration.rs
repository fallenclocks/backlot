//! End-to-end verification suite for Epic #34 Phase 3 (Layer 5):
//! 1. C-ABI `v0.12` `RuntimeAppearanceSurface` body scalars + dynamic sockets +
//!    `PreIkAlignmentHint::contact_overrides` dynamically steering live corridor targets.
//! 2. Real baked `.bsdf` cavity grids (`head_oral.bsdf`, `vaginal_corridor.bsdf`,
//!    `anal_corridor.bsdf`) auto-deriving centerline waypoints (`extract_corridor_profile`) and
//!    refining live `CorridorExtendedOutput` (`sdf_sampled`, lumen radial strain, tissue-wall
//!    push-in).
//! 3. `schema_version = 2` manifests with per-role `[scenes.nodes.postures.<role>]` and slim
//!    `[[scenes.nodes.contacts]]` on asymmetric seated/standing scenes.
//! 4. Authored-grip-first local SDF finger clamping (`<= 15 deg` on penetrating digits, zero
//!    overrides on clear authored grips, full procedural wrap fallback when fingerless).
//! 5. Verbose multi-penetration integration suite exercising `oral`, `vaginal`, `anal`, and
//!    simultaneous 3-actor multi-orifice penetration (`vaginal + anal + oral`) with rectovaginal
//!    septum clearance (`>= 10 mm`), zero arm-elbow snaps, and zero cross-region facial/pelvic
//!    bleed.

use std::{collections::BTreeMap, f32::consts::PI, path::PathBuf, sync::Arc};

use backlot_bridge::{
    bones::{
        SKEL_PELVIS, SKEL_R_FINGER00, SKEL_R_FINGER01, SKEL_R_FINGER02, SKEL_R_FINGER10,
        SKEL_R_FINGER11, SKEL_R_FINGER12, SKEL_R_FINGER20, SKEL_R_FINGER21, SKEL_R_FINGER22,
        SKEL_R_FINGER30, SKEL_R_FINGER31, SKEL_R_FINGER32, SKEL_R_FINGER40, SKEL_R_FINGER41,
        SKEL_R_FINGER42, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM, SKEL_SPINE0,
    },
    hash_canonical_str, resolve_bone_id, AnatomyIdentityKey, AnchorSnapshot, AttachedPropSnapshot,
    BonePoseOverride, EntityHandle, GameBridge, GraspArchetype, MockBridge, PropGeometry,
    SceneCommand, SkeletonMetrics, StampedCommand, TransformPod, WorldSnapshot,
};
use backlot_stage::{
    clamp_authored_fingers_to_prop_sdf, compute_posture_surface_support,
    has_authored_finger_tracks, lint_manifest, load_packs_from_dir, parse_manifest_toml,
    solve_corridor_contact_extended, synthesize_grasp_with_station, ActorContextView,
    AnchorSlotKind, Bclip, BclipFlags, BclipHeader, BclipLibrary, BclipTrack, CoreMeter,
    CorridorExtendedOptions, CorridorGeometry, CorridorSolveInput, DirectionalBodyMetricsMm,
    GraspRequest, HandSide, LintSeverity, LocalSdfGrid, LocalSdfLibrary, ManifestManager,
    MicroSolveHooks, MicroSolveIntent, MicroSolvePreIkHint, MicroSolveSocketPose, PostureState,
    RelMetric, RuntimeAppearanceSurface, RuntimeSocketOverride, ScenePhase, SceneRunner,
    WillingnessResult, BCLIP_VERSION, MAX_AUTHORED_FINGER_SDF_CLAMP_DEG,
};
use glam::{Quat, Vec3};

#[derive(Debug)]
struct TestActorCtx;

impl ActorContextView for TestActorCtx {
    fn tick(&self) -> u64 {
        1
    }

    fn core_meter(&self, _: EntityHandle, _: CoreMeter) -> Option<f32> {
        Some(0.7)
    }

    fn custom_meter(&self, _: EntityHandle, _: backlot_bridge::InternedId) -> Option<f32> {
        None
    }

    fn has_status_tag(&self, _: EntityHandle, _: backlot_bridge::InternedId) -> bool {
        false
    }

    fn relationship(&self, _: EntityHandle, _: EntityHandle, _: RelMetric) -> f32 {
        0.6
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

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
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

fn load_custom_body_sdfs(pack_id: &str) -> Arc<LocalSdfLibrary> {
    let sdfs_dir = repo_root()
        .join("showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/sdfs");
    let mut lib = LocalSdfLibrary::new();
    for file in [
        "head_oral.bsdf",
        "vaginal_corridor.bsdf",
        "anal_corridor.bsdf",
        "pelvis_corridor.bsdf",
    ] {
        let path = sdfs_dir.join(file);
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let grid = Arc::new(
            LocalSdfGrid::from_bytes(&bytes)
                .unwrap_or_else(|e| panic!("failed to parse {}: {e}", path.display())),
        );
        let rel = format!("sdfs/{file}");
        lib.insert(rel.clone(), Arc::clone(&grid));
        lib.insert_for_pack(pack_id, &rel, grid);
    }
    Arc::new(lib)
}

fn make_constant_bclip(clip_id: &str, tracks: Vec<(u16, Option<[f32; 3]>, Option<Quat>)>) -> Arc<Bclip> {
    let frame_count = 30u32;
    let bclip_tracks: Vec<BclipTrack> = tracks
        .into_iter()
        .map(|(bone_id, t, r)| BclipTrack {
            bone_id,
            translations: t.map(|v| vec![v; frame_count as usize]),
            rotations: r.map(|q| vec![q.normalize().to_array(); frame_count as usize]),
        })
        .collect();
    Arc::new(Bclip {
        header: BclipHeader {
            version: BCLIP_VERSION,
            flags: BclipFlags::LOOPING | BclipFlags::TPOSE_REFERENCE,
            fps: 30,
            bone_count: bclip_tracks.len() as u16,
            frame_count,
            marker_count: 0,
            reserved: 950,
            duration_ms: 1000,
            clip_id_hash: hash_canonical_str(clip_id),
        },
        tracks: bclip_tracks,
        root_motion: None,
        markers: Vec::new(),
    })
}

struct TestPreIkOverrideHook {
    socket_hash: u64,
    parent_bone_id: u16,
    offset_local_m: [f32; 3],
    normal_local: [f32; 3],
    opening_radius_m: f32,
}

impl MicroSolveHooks for TestPreIkOverrideHook {
    fn on_scene_intent(&self, _: &MicroSolveIntent) {}

    fn on_pre_ik(&self, _: &MicroSolveIntent) -> MicroSolvePreIkHint {
        let mut overrides = [MicroSolveSocketPose::default(); 4];
        overrides[0] = MicroSolveSocketPose {
            socket_hash: self.socket_hash,
            parent_bone_id: self.parent_bone_id,
            offset_local_m: self.offset_local_m,
            normal_local: self.normal_local,
            opening_radius_m: self.opening_radius_m,
        };
        MicroSolvePreIkHint {
            has_pelvis_delta: false,
            pelvis_delta_mm: [0.0; 3],
            pelvis_pitch_delta_rad: 0.0,
            contact_override_count: 1,
            contact_overrides: overrides,
        }
    }

    fn on_post_ik(&self, _: &MicroSolveIntent) {}
}

#[test]
fn pillar31_v012_runtime_appearance_scalars_sockets_and_pre_ik_hint_steer_live_corridor() {
    let manifest_toml = r#"
schema_version = 2

[pack]
id = "test.epic34.pillar31"
name = "Epic 34 Pillar 3.1 C-ABI v0.12 Surface & Pre-IK Override Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.probe_tip]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.14, 0.0]
proxy_part = "pelvis"
kind = "point"
entry_radius_m = 0.020
compliance = 0.0

[sockets.pelvic_corridor]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.070, -0.030]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.140
compliance = 0.0

[[scenes]]
id = "v012_surface_override"
display_name = "v0.12 Runtime Surface & Pre-IK Contact Override"
entry_node = "loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "probe_tip"
  target_socket = "pelvic_corridor"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.140

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@p31"
  anim_clip = "init"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@p31"
  anim_clip = "targ"
  bone_mask = "full"
"#;
    let pack = parse_manifest_toml(manifest_toml).expect("parse v2 manifest");
    let lint = lint_manifest(&pack);
    assert!(
        lint.iter().all(|i| i.severity != LintSeverity::Error),
        "lint errors: {lint:?}"
    );

    let mut bridge = MockBridge::default();
    let skel = SkeletonMetrics::preset_average();
    let h_init = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::new(0.0, -0.22, 0.0), Quat::from_rotation_z(PI)),
        skel,
        true,
    );
    let h_targ = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
        skel,
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let key = AnatomyIdentityKey::default();

    // 1. Verify RuntimeAppearanceSurface scalar modulation (`breast_volume`, `muscle_mass`, `body_fat`,
    //    `garment_support`, `age_norm`) + dynamic `sockets` resolution.
    let baseline = runner
        .body_profiles_mut()
        .resolve_for_actor(h_targ, key, skel, &[]);
    let sock_hash = hash_canonical_str("pelvic_corridor");
    runner.body_profiles_mut().upsert_runtime_surface(
        h_targ,
        RuntimeAppearanceSurface {
            directional_mm: DirectionalBodyMetricsMm {
                chest_anterior_mm: 0,
                chest_posterior_mm: 0,
                chest_width_mm: 0,
                belly_anterior_mm: 0,
                belly_posterior_mm: 0,
                waist_width_mm: 0,
                pelvis_anterior_mm: 0,
                pelvis_posterior_mm: 0,
                hip_width_mm: 0,
                shoulder_width_mm: 0,
                arm_radius_mm: 0,
                thigh_radius_mm: 0,
            },
            age_norm: 0.25,
            muscle_mass: 0.90,
            body_fat: 0.75,
            breast_volume: 1.85,
            garment_support: 0.45,
            sockets: vec![RuntimeSocketOverride {
                socket_hash: sock_hash,
                parent_bone_id: SKEL_PELVIS,
                offset_local_m: [0.0, -0.095, -0.020],
                normal_local: [0.0, 1.0, 0.0],
                opening_radius_m: 0.032,
            }],
            revision: 1,
        },
    );
    let with_surface = runner
        .body_profiles_mut()
        .resolve_for_actor(h_targ, key, skel, &[]);
    assert!(
        with_surface.directional_mm.chest_anterior_mm > baseline.directional_mm.chest_anterior_mm,
        "breast_volume=1.85 + body_fat=0.75 must expand chest_anterior_mm ({} vs {})",
        with_surface.directional_mm.chest_anterior_mm,
        baseline.directional_mm.chest_anterior_mm
    );
    assert!(
        with_surface.directional_mm.shoulder_width_mm > baseline.directional_mm.shoulder_width_mm,
        "muscle_mass=0.90 must widen shoulder_width_mm ({} vs {})",
        with_surface.directional_mm.shoulder_width_mm,
        baseline.directional_mm.shoulder_width_mm
    );
    assert!(
        with_surface.directional_mm.belly_anterior_mm > baseline.directional_mm.belly_anterior_mm,
        "body_fat=0.75 must expand belly_anterior_mm ({} vs {})",
        with_surface.directional_mm.belly_anterior_mm,
        baseline.directional_mm.belly_anterior_mm
    );
    let resolved_sock = with_surface
        .resolve_runtime_socket("pelvic_corridor")
        .expect("runtime socket override must resolve by canonical hash");
    assert!((resolved_sock.opening_radius_m - 0.032).abs() < 1e-5);

    // 2. Run live SceneRunner with RuntimeSocketOverride first, then override on Frame T with
    //    `MicroSolvePreIkHint::contact_overrides` (tighter radius 0.016 m & shifted entry -0.115 m)
    //    and verify immediate Frame-T radial strain & depth response!
    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.epic34.pillar31:v012_surface_override"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
    let mut cmds = Vec::new();
    for tick in 1u64..=15 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick_with_ground_probes_and_micro_hooks(
            &world,
            &mut manager,
            &TestActorCtx,
            None,
            None,
            None,
            None,
            &mut cmds,
        );
        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }
    assert_eq!(runner.scene_phase(sid), Some(&ScenePhase::Playing));
    let tel_surface_only = runner
        .corridor_telemetry(sid, "pelvic_corridor")
        .expect("corridor telemetry under RuntimeSocketOverride");

    let hook = TestPreIkOverrideHook {
        socket_hash: sock_hash,
        parent_bone_id: SKEL_PELVIS,
        offset_local_m: [0.0, -0.115, -0.020],
        normal_local: [0.0, 1.0, 0.0],
        opening_radius_m: 0.016,
    };
    bridge.capture_snapshot(16, &mut world);
    world.delta_sec = 1.0 / 60.0;
    cmds.clear();
    runner.tick_with_ground_probes_and_micro_hooks(
        &world,
        &mut manager,
        &TestActorCtx,
        None,
        None,
        None,
        Some(&hook),
        &mut cmds,
    );
    let tel_with_pre_ik = runner
        .corridor_telemetry(sid, "pelvic_corridor")
        .expect("corridor telemetry under PreIkAlignmentHint::contact_overrides");

    assert!(
        tel_with_pre_ik.depth_m > tel_surface_only.depth_m + 0.010,
        "PreIk contact_override shifting entry forward by 20 mm must increase live depth immediately: before={:.4} m after={:.4} m",
        tel_surface_only.depth_m,
        tel_with_pre_ik.depth_m
    );
    assert!(
        tel_with_pre_ik.radial_strain > tel_surface_only.radial_strain * 1.4,
        "PreIk contact_override tightening opening_radius_m 32mm->16mm must increase live radial_strain immediately: before={:.3} after={:.3}",
        tel_surface_only.radial_strain,
        tel_with_pre_ik.radial_strain
    );
}

#[test]
fn pillar32_real_bsdf_grids_auto_derive_waypoints_and_refine_corridor_strain_and_wall_pushin() {
    let sdfs_dir = repo_root()
        .join("showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/sdfs");

    // 1. Validate `extract_corridor_profile` on all 3 real baked binary `.bsdf` grids!
    let specs = [
        ("head_oral.bsdf", Vec3::new(0.0, -0.095, 0.046), Vec3::Y, 0.115_f32),
        (
            "vaginal_corridor.bsdf",
            Vec3::new(0.0, -0.072, -0.0295),
            (Quat::from_rotation_x(47.1_f32.to_radians()) * Vec3::Y).normalize(),
            0.115_f32,
        ),
        (
            "anal_corridor.bsdf",
            Vec3::new(0.0, 0.0785, -0.0458),
            (Quat::from_euler(glam::EulerRot::XYZ, (-1.8_f32).to_radians(), 0.0, PI) * Vec3::Y)
                .normalize(),
            0.090_f32,
        ),
    ];

    let mut vaginal_grid_opt: Option<LocalSdfGrid> = None;
    for (file, entry_local, inward_local, max_depth_m) in specs {
        let bytes = std::fs::read(sdfs_dir.join(file)).expect("read .bsdf");
        let grid = LocalSdfGrid::from_bytes(&bytes).expect("parse .bsdf");
        let profile = grid.extract_corridor_profile(entry_local, inward_local, max_depth_m, 5);
        assert!(
            profile.len() >= 3,
            "{file}: expected >= 3 auto-derived centerline samples, got {}",
            profile.len()
        );
        let mut prev_depth = -1.0_f32;
        for s in &profile {
            assert!(s.center_local.is_finite(), "{file}: non-finite sample center");
            assert!(
                s.depth_m > prev_depth,
                "{file}: depths must be strictly increasing ({} <= {prev_depth})",
                s.depth_m
            );
            assert!(
                s.lumen_radius_m >= 0.005 && s.lumen_radius_m <= 0.060,
                "{file}: unexpected lumen_radius_m={:.4} at depth {:.4}",
                s.lumen_radius_m,
                s.depth_m
            );
            prev_depth = s.depth_m;
        }
        if file == "vaginal_corridor.bsdf" {
            vaginal_grid_opt = Some(grid);
        }
    }

    // 2. Direct `solve_corridor_contact_extended` with live `.bsdf`:
    //    verify `sdf_sampled`, positive centerline clearance, and negative-SDF tissue-wall push-in!
    let vag_grid = vaginal_grid_opt.expect("vaginal grid");
    let vag_entry = Vec3::new(0.0, -0.072, -0.0295);
    let vag_rot = Quat::from_rotation_x(47.1_f32.to_radians());
    let vag_world = TransformPod::from_glam(vag_entry, vag_rot);
    let corridor = CorridorGeometry {
        entry_radius_m: 0.024,
        min_depth_m: 0.0,
        max_depth_m: 0.125,
        curve_bend_deg: [0.0, 0.0],
        max_cone_deg: 42.0,
    };
    let opts = CorridorExtendedOptions {
        parent_scale: 1.0,
        corridor_sdf: Some((&vag_grid, TransformPod::IDENTITY)),
        ..Default::default()
    };

    // Centerline slim probe (12 mm radius) 40 mm inside the vaginal lumen (16 mm SDF lumen radius):
    // must report positive SDF clearance (> 0), while a 20 mm probe at the same spot reports
    // radial strain > 1.0 against the `.bsdf` lumen radius.
    let inward = (vag_rot * Vec3::Y).normalize();
    let tip_center = vag_entry + inward * 0.040;
    let in_center = CorridorSolveInput {
        corridor_world: vag_world,
        corridor: corridor.clone(),
        probe_base_world: TransformPod::from_glam(vag_entry - inward * 0.10, vag_rot),
        probe_tip_world: tip_center,
        probe_radius_m: 0.012,
        chain: None,
        prev_depth_m: Some(0.035),
        dt: 1.0 / 60.0,
        probe_yield: 1.0,
        corridor_yield: 0.0,
    };
    let out_center = solve_corridor_contact_extended(&in_center, &opts, None);
    assert!(out_center.sdf_sampled, "on-axis probe must sample .bsdf");
    assert!(
        out_center.sdf_clearance_m.is_some_and(|d| d > 0.0),
        "slim centerline probe inside open vaginal lumen must have positive SDF clearance, got {:?}",
        out_center.sdf_clearance_m
    );
    assert!(
        out_center.sdf_lumen_radius_m.is_some_and(|r| r >= 0.010),
        "centerline probe must report positive SDF lumen radius, got {:?}",
        out_center.sdf_lumen_radius_m
    );
    let mut in_thick = in_center.clone();
    in_thick.probe_radius_m = 0.020;
    let out_thick = solve_corridor_contact_extended(&in_thick, &opts, None);
    assert!(
        out_thick.base.telemetry.radial_strain > 1.0,
        "20 mm probe inside 16 mm .bsdf lumen must show radial_strain > 1.0, got {:.3}",
        out_thick.base.telemetry.radial_strain
    );

    // Off-axis probe shifted 32 mm laterally into the solid tissue wall (SDF < 0), toward
    // either wall. The authored corridor (24 mm) is wider than the real lumen, so without the
    // grid the play-limited kinematic target rubs the near wall.
    let opts_without_grid = CorridorExtendedOptions {
        parent_scale: 1.0,
        ..Default::default()
    };
    for side in [1.0_f32, -1.0] {
        let mut in_wall = in_center.clone();
        in_wall.probe_tip_world = tip_center + Vec3::new(0.032 * side, 0.0, 0.0);
        let out_wall = solve_corridor_contact_extended(&in_wall, &opts, None);
        assert!(out_wall.sdf_sampled, "off-axis probe must sample .bsdf");
        assert!(
            out_wall.sdf_clearance_m.is_some_and(|d| d < 0.0),
            "probe shifted {:+.0} mm into tissue wall must read negative SDF clearance, got {:?}",
            32.0 * side,
            out_wall.sdf_clearance_m
        );
        assert!(
            out_wall.base.probe_position_correction_world.x * side < -0.004,
            "radial centering must correct the probe back toward the axis, got {:?}",
            out_wall.base.probe_position_correction_world
        );

        // The `.bsdf` wall push acts on the kinematic target (what the effector tracks), so
        // assert there: measured against the real grid, the target's probe surface must end
        // inside the lumen and stay on the authored tip's side of the lumen axis instead of
        // being shoved into the far wall.
        let target = out_wall.base.kinematics_target.centerline_world;
        let plain_target = solve_corridor_contact_extended(&in_wall, &opts_without_grid, None)
            .base
            .kinematics_target
            .centerline_world;
        let (target_wall_dist, _) = vag_grid
            .sample_world(TransformPod::IDENTITY, target)
            .expect("kinematic target inside grid");
        let (plain_wall_dist, _) = vag_grid
            .sample_world(TransformPod::IDENTITY, plain_target)
            .expect("play-limited target inside grid");
        // This baked grid is wide (the 6 mm play-limited target already clears a 12 mm probe by
        // 2 mm), so the push has nothing to correct here; it must simply never make the target
        // worse. The push itself is pinned by the synthetic narrow-lumen unit test in
        // `corridor.rs` (`bsdf_wall_push_keeps_probe_surface_inside_lumen_...`).
        assert!(
            target_wall_dist >= plain_wall_dist - 1e-4,
            "wall push must never move the target toward the wall ({plain_wall_dist:.4} m -> {target_wall_dist:.4} m)"
        );
        assert!(
            target_wall_dist >= in_wall.probe_radius_m - 0.0015,
            "target probe surface must stay inside the lumen: wall distance {target_wall_dist:.4} m < probe radius {} m",
            in_wall.probe_radius_m
        );
        assert!(
            (target - tip_center).x * side > -0.0005,
            "wall push must not carry the target across the lumen axis, got offset {:?}",
            target - tip_center
        );
    }

    // 3. End-to-end SceneRunner with `schema_version = 2` socket omitting `[[depth_waypoints]]`
    //    and binding ONLY `sdf_path = "sdfs/vaginal_corridor.bsdf"`.
    let manifest_toml = r#"
schema_version = 2

[pack]
id = "test.epic34.pillar32"
name = "Zero-Waypoint BSDF Auto-Corridor Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.11, -0.01]
rotation_deg = [30.0, 0.0, 0.0]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]
entry_radius_m = 0.021
segment_radii_m = [0.022, 0.020, 0.017]
segment_lengths_m = [0.048, 0.047, 0.046]
max_bend_per_joint_deg = 22.0
compliance = 0.35

[sockets.vaginal_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.072, -0.0295]
rotation_deg = [47.1, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.120
sdf_path = "sdfs/vaginal_corridor.bsdf"

[[scenes]]
id = "bsdf_auto_waypoints"
display_name = "BSDF Auto Waypoints"
entry_node = "loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "pelvis_probe"
  target_socket = "vaginal_entry"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.120

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@p32"
  anim_clip = "init"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@p32"
  anim_clip = "targ"
  bone_mask = "full"
"#;
    let pack = parse_manifest_toml(manifest_toml).expect("parse v2 bsdf manifest");
    let mut bridge = MockBridge::default();
    let skel = SkeletonMetrics::preset_average();
    let h_init = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::new(0.0, 0.18, 0.0), Quat::IDENTITY),
        skel,
        true,
    );
    let h_targ = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(PI)),
        skel,
        false,
    );
    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    runner.set_local_sdf_library(Some(load_custom_body_sdfs("test.epic34.pillar32")));
    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.epic34.pillar32:bsdf_auto_waypoints"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
    let mut cmds = Vec::new();
    let mut max_depth = f32::NEG_INFINITY;
    for tick in 1u64..=20 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        bridge.execute_commands(tick, &stamp(tick, &cmds));
        if let Some(tel) = runner.corridor_telemetry(sid, "vaginal_entry") {
            assert!(tel.depth_m.is_finite() && tel.radial_strain.is_finite());
            max_depth = max_depth.max(tel.depth_m);
        }
    }
    assert!(
        max_depth > 0.015,
        "zero-waypoint .bsdf corridor must solve positive penetration depth, got {max_depth:.4} m (phase={:?}, all_tel={:?})",
        runner.scene_phase(sid),
        runner.all_corridor_telemetry(sid).iter().map(|(k, t)| (k.clone(), t.depth_m, t.radial_offset_m, t.entry_contact)).collect::<Vec<_>>()
    );
}

#[test]
fn pillar33_schema_v2_asymmetric_seated_scene_merges_surface_support_without_lifting_standing_partner()
{
    let manifest_toml = r#"
schema_version = 2

[pack]
id = "test.epic34.pillar33"
name = "Asymmetric Seated + Standing Schema v2 Test"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[[scenes]]
id = "bench_asymmetric"
display_name = "Asymmetric Bench Interaction"
entry_node = "talk"
allowed_anchors = ["chair", "bench"]

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "talk"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "adjacent_floor"

  [scenes.nodes.postures.target]
  posture = "seated"
  anchor_slot = "on_surface"
  surface_offset_m = 0.02

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@p33"
  anim_clip = "stand"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@p33"
  anim_clip = "sit"
  bone_mask = "full"
"#;
    let pack = parse_manifest_toml(manifest_toml).expect("parse v2 asymmetric manifest");
    let lint = lint_manifest(&pack);
    assert!(
        lint.iter().all(|i| i.severity != LintSeverity::Error),
        "lint errors: {lint:?}"
    );
    let node = &pack.scenes[0].nodes[0];
    assert_eq!(node.posture_for_role("initiator"), Some(PostureState::Standing));
    assert_eq!(node.posture_for_role("target"), Some(PostureState::Seated));
    assert_eq!(
        node.role_posture_spec("initiator").unwrap().anchor_slot,
        AnchorSlotKind::AdjacentFloor
    );
    assert_eq!(
        node.role_posture_spec("target").unwrap().anchor_slot,
        AnchorSlotKind::OnSurface
    );

    let mut bridge = MockBridge::default();
    let skel = SkeletonMetrics::preset_average();
    let h_init = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::new(0.0, -0.75, 0.0), Quat::from_rotation_z(PI)),
        skel,
        true,
    );
    let h_targ = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
        skel,
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    let mut roles = BTreeMap::new();
    roles.insert("initiator".into(), h_init);
    roles.insert("target".into(), h_targ);
    let bench_anchor_id = 9001u64;
    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.epic34.pillar33:bench_asymmetric"),
            roles,
            Some(bench_anchor_id),
            &mut init_cmds,
        )
        .expect("start asymmetric bench scene");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let bench_anchor = AnchorSnapshot {
        anchor_id: bench_anchor_id,
        anchor_type: hash_canonical_str("bench"),
        transform: TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.0), Quat::IDENTITY),
        bounds_half_extents: [0.65, 0.30, 0.50], // surface top at +0.50 m
        host_entity: Some(EntityHandle::new(4242, 1)),
        parent_entity: None,
        parent_bone_hash: 0,
        reserved_by: Some(sid),
    };

    let expected_support = compute_posture_surface_support(PostureState::Seated, skel, 0.52);
    let mut world = WorldSnapshot::with_capacity(4, 64, 4, 2);
    let mut cmds = Vec::new();
    let mut target_pelvis_dz: Option<f32> = None;
    let mut init_pelvis_dz: f32 = 0.0;

    for tick in 1u64..=30 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        world.anchors.clear();
        world.anchors.push(bench_anchor.clone());
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        if runner.scene_phase(sid) == Some(&ScenePhase::Playing) {
            for cmd in &cmds {
                if let SceneCommand::SetPelvisOffset {
                    actor, delta_world, ..
                } = cmd
                {
                    if *actor == h_targ {
                        target_pelvis_dz = Some(delta_world[2]);
                    } else if *actor == h_init {
                        init_pelvis_dz = init_pelvis_dz.max(delta_world[2].abs());
                    }
                }
            }
        }
        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    let targ_dz = target_pelvis_dz.expect("seated on_surface target must receive SetPelvisOffset");
    assert!(
        (targ_dz - expected_support.surface_pelvis_delta_z_m).abs() < 0.05,
        "seated on_surface pelvis delta_z={targ_dz:.4}m should match compute_posture_surface_support={:.4}m",
        expected_support.surface_pelvis_delta_z_m
    );
    assert!(
        init_pelvis_dz < 0.05,
        "standing adjacent_floor initiator must NOT be lifted onto bench surface (got {init_pelvis_dz:.4}m)"
    );

    // Clean abort teardown.
    cmds.clear();
    runner.abort_scene(&mut manager, sid, &mut cmds);
    assert!(runner.scene_phase(sid).is_none());
}

#[test]
fn pillar34_authored_grip_first_preserves_clear_digits_clamps_penetrating_within_15_deg_and_falls_back_when_fingerless()
{
    let bottle = PropGeometry::from_min_max(
        "p_bottlemedicine01x",
        0,
        [-0.034, -0.033, -0.109],
        [0.034, 0.033, 0.109],
    );
    let radii = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012];
    let req = GraspRequest {
        side: HandSide::Right,
        archetype: GraspArchetype::CylinderWrap,
        prop: bottle,
        hand_scale: 1.0,
        grip_pressure: 0.78,
        has_four_phalanx_fingers: false,
    };
    let synth = synthesize_grasp_with_station(&req, None, &radii, None, Some(0.42), None);
    assert!(
        synth.finger_overrides.len() >= 15,
        "procedural wrap fallback must drive all 5 digits (15+ bones)"
    );

    let r_finger_bones = [
        SKEL_R_FINGER00,
        SKEL_R_FINGER01,
        SKEL_R_FINGER02,
        SKEL_R_FINGER10,
        SKEL_R_FINGER11,
        SKEL_R_FINGER12,
        SKEL_R_FINGER20,
        SKEL_R_FINGER21,
        SKEL_R_FINGER22,
        SKEL_R_FINGER30,
        SKEL_R_FINGER31,
        SKEL_R_FINGER32,
        SKEL_R_FINGER40,
        SKEL_R_FINGER41,
        SKEL_R_FINGER42,
    ];

    // (A) Realistic clear artist-authored grip (conforming cleanly around the bottle surface with
    //     zero interpenetration, modeled directly from the non-penetrating surface pose):
    let clear_overrides: Vec<BonePoseOverride> = synth.finger_overrides.clone();
    assert!(has_authored_finger_tracks(&clear_overrides, HandSide::Right));
    assert!(!has_authored_finger_tracks(&clear_overrides, HandSide::Left));
    let (clear_clamped, clear_digits, clear_max_deg) = clamp_authored_fingers_to_prop_sdf(
        &req,
        synth.prop_centroid_in_hand_m,
        synth.prop_rot_in_hand,
        &radii,
        None,
        &clear_overrides,
    );
    assert_eq!(clear_digits, 0, "clear authored grip must clamp 0 digits");
    assert!(clear_clamped.is_empty(), "clear authored grip must emit 0 overrides");
    assert_eq!(clear_max_deg, 0.0);

    // (B) Penetrating tight authored fist curling through the bottle barrel:
    let tight_q = Quat::from_axis_angle(Vec3::NEG_Y, 68.0_f32.to_radians()).normalize();
    let tight_overrides: Vec<BonePoseOverride> = r_finger_bones
        .iter()
        .map(|&bone_id| BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: Some(tight_q.to_array()),
            local_scale: None,
            weight: 1.0,
        })
        .collect();
    let (tight_clamped, tight_digits, tight_max_deg) = clamp_authored_fingers_to_prop_sdf(
        &req,
        synth.prop_centroid_in_hand_m,
        synth.prop_rot_in_hand,
        &radii,
        None,
        &tight_overrides,
    );
    assert!(
        tight_digits >= 1 && !tight_clamped.is_empty(),
        "penetrating authored fist must clamp penetrating digits"
    );
    assert!(
        tight_max_deg > 0.0 && tight_max_deg <= MAX_AUTHORED_FINGER_SDF_CLAMP_DEG + 1e-3,
        "local SDF clamp must stay within <= 15 deg budget, got {tight_max_deg:.2} deg"
    );

    // (C) End-to-end SceneRunner check: clear authored `.bclip` emits 0 `__backlot_grasp_fingers`,
    //     whereas fingerless `.bclip` emits full procedural wrap (>= 15 bones)!
    let manifest_toml = r#"
schema_version = 2

[pack]
id = "test.epic34.pillar34"
name = "Authored Grip First Runner Test"
version = "1.0.0"

[assets]
clips_dir = "clips"
props = ["p_bottlemedicine01x"]

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.tonic_vial_tip]
parent_bone = "SKEL_R_Hand"
grasp_archetype = "cylinder_wrap"
align_mode = "align_normal"
prop_model = "p_bottlemedicine01x"
prop_dimensions_m = [0.068, 0.066, 0.218]
prop_pivot_local_m = [0.0, 0.0, 0.0]
grip_station_fraction = 0.42
kind = "point"
entry_radius_m = 0.012
segment_radii_m = [0.034, 0.034, 0.034, 0.034, 0.034, 0.034, 0.012, 0.012]

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.10, 0.035]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.065

[[scenes]]
id = "grip_test"
display_name = "Grip Test"
entry_node = "hold"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "hold"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "tonic_vial_tip"
  target_socket = "mouth_entry"
  max_cone_deg = 38.0
  min_depth_m = 0.0
  max_depth_m = 0.065

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@p34"
  anim_clip = "init"
  bclip_path = "clips/init.bclip"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@p34"
  anim_clip = "targ"
  bclip_path = "clips/targ.bclip"
  bone_mask = "full"

  [[scenes.nodes.keyframes]]
  time_sec = 0.0
  kind = "prop_attach"
  role = "initiator"
  params = { prop = "p_bottlemedicine01x", bone = "SKEL_R_Hand" }
"#;
    let pack = parse_manifest_toml(manifest_toml).expect("parse grip manifest");
    let grasp_clip_hash = hash_canonical_str("__backlot_grasp_fingers:clip");
    let bottle_hash = hash_canonical_str("p_bottlemedicine01x");

    let run_case = |init_tracks: Vec<(u16, Option<[f32; 3]>, Option<Quat>)>| -> usize {
        let mut bridge = MockBridge::default();
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, -0.55, 0.0), Quat::from_rotation_z(PI)),
            skel,
            true,
        );
        let h_targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            skel,
            false,
        );
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(std::slice::from_ref(&pack), &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        let mut clips = BclipLibrary::new();
        clips.insert_for_pack(
            "test.epic34.pillar34",
            "clips/init.bclip",
            make_constant_bclip("init", init_tracks),
        );
        clips.insert_for_pack(
            "test.epic34.pillar34",
            "clips/targ.bclip",
            make_constant_bclip("targ", vec![(SKEL_SPINE0, None, Some(Quat::IDENTITY))]),
        );
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let _sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.epic34.pillar34:grip_test"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start grip_test");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let mut cmds = Vec::new();
        let mut steady_grasp_bones = 0usize;
        for tick in 1u64..=45 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            world.attached_props.clear();
            let mut bottle_snap = AttachedPropSnapshot::from_half_extents(
                h_init,
                bottle_hash,
                SKEL_R_HAND,
                [0.034, 0.033, 0.109],
            );
            bottle_snap.radius_m = 0.034;
            world.attached_props.push(bottle_snap);
            cmds.clear();
            runner.tick_with_clips(&world, &mut manager, &TestActorCtx, None, Some(&clips), &mut cmds);
            if tick >= 30 {
                for cmd in &cmds {
                    if let SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash,
                        overrides,
                        ..
                    } = cmd
                    {
                        if *actor == h_init && *clip_hash == grasp_clip_hash {
                            steady_grasp_bones = steady_grasp_bones.max(overrides.len());
                        }
                    }
                }
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
        }
        steady_grasp_bones
    };

    // Case 1: Clear authored finger tracks (computed against the actor's calibrated hand and
    // actual phalanx count so all 5 digits genuinely clear the bottle surface) -> 0 grasp overrides
    // once the `.bclip` blend-in inertialization settles!
    let mut cal_bridge = MockBridge::default();
    let cal_h = cal_bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
    let mut cal_world = WorldSnapshot::with_capacity(2, 64, 1, 1);
    cal_bridge.capture_snapshot(0, &mut cal_world);
    let cal_actor = cal_world.actors.iter().find(|a| a.handle == cal_h).unwrap();
    let cal_hand = cal_actor.calibrated_hand(true);
    let cal_four_phalanx = cal_world
        .bones_for(cal_actor)
        .iter()
        .any(|&(id, _)| id == backlot_bridge::bones::SKEL_R_FINGER13);
    let mut cal_req = req.clone();
    cal_req.has_four_phalanx_fingers = cal_four_phalanx;
    let cal_synth = synthesize_grasp_with_station(&cal_req, None, &radii, cal_hand, Some(0.42), None);
    let mut clear_tracks: Vec<(u16, Option<[f32; 3]>, Option<Quat>)> = cal_synth
        .finger_overrides
        .iter()
        .map(|ov| (ov.bone_id, None, ov.local_rotation.map(Quat::from_array)))
        .collect();
    clear_tracks.push((SKEL_SPINE0, None, Some(Quat::IDENTITY)));
    assert_eq!(
        run_case(clear_tracks),
        0,
        "SceneRunner must NOT overwrite clear artist-authored finger tracks"
    );

    // Case 2: Fingerless `.bclip` -> full procedural wrap synthesis (>= 15 finger bones).
    let fingerless_count = run_case(vec![(SKEL_SPINE0, None, Some(Quat::IDENTITY))]);
    assert!(
        fingerless_count >= 15,
        "fingerless .bclip must fall back to full procedural wrap (>= 15 bones), got {fingerless_count}"
    );
}

#[test]
fn pillar35_verbose_multi_penetration_suite_oral_vaginal_anal_and_3actor_double_penetration() {
    let facial_clip_hash = hash_canonical_str("__backlot_anatomical_facial:clip");
    let genital_chain_ids = [
        resolve_bone_id("AUX_genital_01"),
        resolve_bone_id("AUX_genital_02"),
        resolve_bone_id("AUX_genital_03"),
    ];
    let bottle_hash = hash_canonical_str("p_bottlemedicine01x");

    // -------------------------------------------------------------------------
    // Part A: Oral penetration (`schema_version = 2` tonic-care + head_oral.bsdf)
    // -------------------------------------------------------------------------
    {
        let pack_dir = repo_root()
            .join("showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
        let loaded = load_packs_from_dir(&pack_dir).expect("load v2 tonic-care pack");
        assert_eq!(loaded.packs[0].schema_version, 2);
        let mut clips = BclipLibrary::new();
        clips
            .load_dir_for_pack("backlot.poc.tonic-care", &pack_dir, "clips")
            .expect("load tonic-care clips");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        for scene in &loaded.packs[0].scenes {
            for node in &scene.nodes {
                for clip_spec in &node.clips {
                    if let Some(rel) = clip_spec.bclip_path.as_deref() {
                        if let Some(bclip) =
                            clips.get_for_pack(Some("backlot.poc.tonic-care"), rel)
                        {
                            if bclip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
                                let clip_hash = if clip_spec.anim_clip.is_empty() {
                                    hash_canonical_str(rel)
                                } else {
                                    backlot_bridge::joaat(&clip_spec.anim_clip) as u64
                                };
                                bridge.register_tpose_clip(clip_hash);
                            }
                        }
                    }
                }
            }
        }
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, 1.50, 0.0), Quat::IDENTITY),
            skel,
            true,
        );
        let h_targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(PI)),
            skel,
            false,
        );
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&loaded.packs, &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        runner.set_local_sdf_library(Some(load_custom_body_sdfs("backlot.poc.tonic-care")));
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("backlot.poc.tonic-care:tonic_care_feed"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start tonic_care_feed");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let mut cmds = Vec::new();
        let mut max_depth = f32::NEG_INFINITY;
        let mut saw_facial = false;
        let mut saw_deform = false;
        let mut worst_elbow_dz = f32::NEG_INFINITY;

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
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    ..
                } = cmd
                {
                    if *actor == h_targ && *clip_hash == facial_clip_hash && !overrides.is_empty() {
                        saw_facial = true;
                    }
                }
            }
            if let Some(tel) = runner.corridor_telemetry(sid, "mouth_entry") {
                assert!(tel.depth_m.is_finite() && tel.radial_strain.is_finite());
                max_depth = max_depth.max(tel.depth_m);
            }
            if !runner.active_deform_buffer().primitives_for_actor(h_targ).is_empty() {
                saw_deform = true;
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
            if runner.scene_phase(sid) == Some(&ScenePhase::Playing) {
                bridge.capture_snapshot(tick, &mut world);
                let init_snap = world.actors.iter().find(|a| a.handle == h_init).unwrap();
                let bones = world.bones_for(init_snap);
                let sh = bones.iter().find(|&&(id, _)| id == SKEL_R_UPPER_ARM).unwrap().1;
                let el = bones.iter().find(|&&(id, _)| id == SKEL_R_FOREARM).unwrap().1;
                worst_elbow_dz = worst_elbow_dz.max(el.position[2] - sh.position[2]);
            }
        }
        assert!(max_depth > 0.015, "oral penetration depth must exceed 15 mm, got {max_depth:.4} m");
        assert!(saw_facial, "oral penetration must drive facial jaw/lip overrides");
        assert!(saw_deform, "oral penetration must emit Tier-2 facial deform fields");
        assert!(
            worst_elbow_dz < 0.05,
            "oral arm IK must never snap elbow overhead (worst elbow_dz={worst_elbow_dz:+.3} m)"
        );
        cmds.clear();
        runner.abort_scene(&mut manager, sid, &mut cmds);
        assert!(runner.scene_phase(sid).is_none());
    }

    // -------------------------------------------------------------------------
    // Part B: Vaginal curved corridor + multi-corridor arbitration (`schema_version = 2` + .bsdf)
    // -------------------------------------------------------------------------
    {
        let vag_manifest = r#"
schema_version = 2

[pack]
id = "test.epic34.vaginal-qa"
name = "Curved Vaginal Corridor + Multi-Corridor Arbitration QA"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_probe]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.110, -0.010]
rotation_deg = [-30.0, 0.0, 180.0]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]
entry_radius_m = 0.022
segment_radii_m = [0.022, 0.020, 0.017]
segment_lengths_m = [0.0484, 0.0474, 0.0464]
max_bend_per_joint_deg = 22.0
compliance = 0.35

[sockets.vaginal_entry]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
offset_local = [0.0, -0.0720, -0.0295]
rotation_deg = [47.1, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.125
hold_aim_angle_deg = 42.0
approach_angle_deg = 120.0
sdf_path = "sdfs/vaginal_corridor.bsdf"

[sockets.oral_cavity]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.0950, 0.0460]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.025
min_depth_m = 0.0
max_depth_m = 0.120
sdf_path = "sdfs/head_oral.bsdf"

[[scenes]]
id = "vaginal_curved_qa"
display_name = "Curved Vaginal Corridor + Candidate Arbitration QA"
entry_node = "loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "pelvis_probe"
  target_socket = "vaginal_entry"
  candidate_targets = ["vaginal_entry", "oral_cavity"]
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.125

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@vag"
  anim_clip = "init"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@vag"
  anim_clip = "targ"
  bone_mask = "full"
"#;
        let pack = parse_manifest_toml(vag_manifest).expect("parse vaginal v2 manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, 0.14, 0.0), Quat::IDENTITY),
            skel,
            true,
        );
        let h_targ = bridge.spawn_actor(
            2,
            TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(PI)),
            skel,
            false,
        );
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        runner.set_local_sdf_library(Some(load_custom_body_sdfs("test.epic34.vaginal-qa")));
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.epic34.vaginal-qa:vaginal_curved_qa"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start vaginal_curved_qa");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let mut cmds = Vec::new();
        let mut max_depth = f32::NEG_INFINITY;
        let mut saw_facial = false;
        let mut saw_chain = false;
        let mut saw_deform = false;

        for tick in 1u64..=30 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    ..
                } = cmd
                {
                    if *actor == h_targ && *clip_hash == facial_clip_hash && !overrides.is_empty() {
                        saw_facial = true;
                    }
                    if *actor == h_init
                        && overrides
                            .iter()
                            .any(|o| genital_chain_ids.contains(&o.bone_id) && o.weight > 0.25)
                    {
                        saw_chain = true;
                    }
                }
            }
            if let Some(tel) = runner.corridor_telemetry(sid, "vaginal_entry") {
                assert!(tel.depth_m.is_finite() && tel.radial_strain.is_finite());
                max_depth = max_depth.max(tel.depth_m);
            }
            if !runner.active_deform_buffer().primitives_for_actor(h_targ).is_empty() {
                saw_deform = true;
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
        }
        assert!(
            max_depth > 0.015,
            "vaginal curved corridor depth must exceed 15 mm, got {max_depth:.4} m (phase={:?}, all_tel={:?})",
            runner.scene_phase(sid),
            runner.all_corridor_telemetry(sid).iter().map(|(k, t)| (k.clone(), t.depth_m, t.entry_contact)).collect::<Vec<_>>()
        );
        assert!(saw_deform, "vaginal corridor must emit Tier-2 pelvic deform fields");
        assert!(saw_chain, "vaginal corridor must drive AUX_genital_01..03 chain conformance");
        assert!(
            runner.corridor_telemetry(sid, "oral_cavity").is_none(),
            "multi-corridor arbitration must select vaginal_entry and reject oral_cavity"
        );
        assert!(!saw_facial, "vaginal corridor must NEVER bleed into facial jaw/lip solver");
        cmds.clear();
        runner.abort_scene(&mut manager, sid, &mut cmds);
        assert!(runner.scene_phase(sid).is_none());
    }

    // -------------------------------------------------------------------------
    // Part C: Posterior Anal penetration (`schema_version = 2` + anal_corridor.bsdf)
    // -------------------------------------------------------------------------
    {
        let anal_manifest = r#"
schema_version = 2

[pack]
id = "test.epic34.anal-qa"
name = "Posterior Anal Corridor + BSDF QA"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_probe_anal]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.105, -0.045]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]
entry_radius_m = 0.017
segment_radii_m = [0.020, 0.018, 0.016]
segment_lengths_m = [0.0484, 0.0474, 0.0464]
max_bend_per_joint_deg = 22.0
compliance = 0.10

[sockets.anal_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0785, -0.0458]
rotation_deg = [-1.8, 0.0, 180.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.017
min_depth_m = 0.0
max_depth_m = 0.105
hold_aim_angle_deg = 32.0
approach_angle_deg = 90.0
sdf_path = "sdfs/anal_corridor.bsdf"

[[scenes]]
id = "anal_posterior_qa"
display_name = "Posterior Anal Penetration QA"
entry_node = "loop"

[[scenes.roles]]
slot = "initiator"
required = true

[[scenes.roles]]
slot = "target"
required = true

[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.initiator]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "initiator"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "pelvis_probe_anal"
  target_socket = "anal_entry"
  max_cone_deg = 32.0
  min_depth_m = 0.0
  max_depth_m = 0.105

  [[scenes.nodes.clips]]
  role = "initiator"
  anim_dict = "test@anal"
  anim_clip = "init"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@anal"
  anim_clip = "targ"
  bone_mask = "full"
"#;
        let pack = parse_manifest_toml(anal_manifest).expect("parse anal v2 manifest");
        let mut bridge = MockBridge::new(1.0 / 60.0);
        let skel = SkeletonMetrics::preset_average();
        // Initiator behind target (+Y) facing -Y into target's posterior anal corridor (~63 mm depth).
        let h_init = bridge.spawn_actor(
            1,
            TransformPod::from_glam(Vec3::new(0.0, 0.12, 0.0), Quat::IDENTITY),
            skel,
            true,
        );
        let h_targ = bridge.spawn_actor(2, TransformPod::IDENTITY, skel, false);
        let mut init_cmds = Vec::new();
        let mut manager = ManifestManager::new(&[pack], &mut init_cmds);
        let mut runner = SceneRunner::new(4);
        runner.set_local_sdf_library(Some(load_custom_body_sdfs("test.epic34.anal-qa")));
        let mut roles = BTreeMap::new();
        roles.insert("initiator".into(), h_init);
        roles.insert("target".into(), h_targ);
        let sid = runner
            .start_scene(
                &mut manager,
                hash_canonical_str("test.epic34.anal-qa:anal_posterior_qa"),
                roles,
                None,
                &mut init_cmds,
            )
            .expect("start anal_posterior_qa");
        bridge.execute_commands(0, &stamp(0, &init_cmds));

        let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
        let mut cmds = Vec::new();
        let mut max_depth = f32::NEG_INFINITY;
        let mut saw_facial = false;
        let mut saw_chain = false;
        let mut saw_deform = false;
        for tick in 1u64..=30 {
            bridge.capture_snapshot(tick, &mut world);
            world.delta_sec = 1.0 / 60.0;
            cmds.clear();
            runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
            for cmd in &cmds {
                if let SceneCommand::ApplyBonePoseOverrides {
                    actor,
                    clip_hash,
                    overrides,
                    ..
                } = cmd
                {
                    if *actor == h_targ && *clip_hash == facial_clip_hash && !overrides.is_empty() {
                        saw_facial = true;
                    }
                    if *actor == h_init
                        && overrides
                            .iter()
                            .any(|o| genital_chain_ids.contains(&o.bone_id) && o.weight > 0.25)
                    {
                        saw_chain = true;
                    }
                }
            }
            if let Some(tel) = runner.corridor_telemetry(sid, "anal_entry") {
                assert!(tel.depth_m.is_finite() && tel.radial_strain.is_finite());
                max_depth = max_depth.max(tel.depth_m);
            }
            if !runner.active_deform_buffer().primitives_for_actor(h_targ).is_empty() {
                saw_deform = true;
            }
            bridge.execute_commands(tick, &stamp(tick, &cmds));
        }
        assert!(
            max_depth > 0.015,
            "posterior anal corridor depth must exceed 15 mm, got {max_depth:.4} m"
        );
        assert!(saw_deform, "anal corridor must emit Tier-2 pelvic deform fields");
        assert!(saw_chain, "anal corridor must drive AUX_genital_01..03 chain conformance");
        assert!(!saw_facial, "anal corridor must NEVER bleed into facial jaw/lip solver");
        cmds.clear();
        runner.abort_scene(&mut manager, sid, &mut cmds);
        assert!(runner.scene_phase(sid).is_none());
    }

    // -------------------------------------------------------------------------
    // Part D: Simultaneous 3-Actor Multi-Orifice Penetration (`vaginal` + `anal` + `oral`) on one
    // receiver (`target`) + rectovaginal septum clearance (`>= 10 mm`, `SEPTUM_MIN_DILATED_MM`)!
    // -------------------------------------------------------------------------
    let dp_manifest = r#"
schema_version = 2

[pack]
id = "test.epic34.triple-penetration"
name = "Simultaneous 3-Actor Multi-Orifice Penetration QA"
version = "1.0.0"

[bone_masks.full]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true

[sockets.pelvis_probe_vag]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.110, -0.010]
rotation_deg = [-30.0, 0.0, 180.0]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]
entry_radius_m = 0.022
segment_radii_m = [0.022, 0.020, 0.017]
segment_lengths_m = [0.0484, 0.0474, 0.0464]
max_bend_per_joint_deg = 22.0
compliance = 0.35

[sockets.pelvis_probe_anal]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, -0.105, -0.045]
proxy_part = "pelvis"
kind = "chain"
chain_bones = ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"]
entry_radius_m = 0.017
segment_radii_m = [0.020, 0.018, 0.016]
segment_lengths_m = [0.0484, 0.0474, 0.0464]
max_bend_per_joint_deg = 22.0
compliance = 0.15

[sockets.oral_probe]
parent_bone = "SKEL_Head"
offset_local = [0.0, -0.140, 0.046]
proxy_part = "head"
kind = "point"
entry_radius_m = 0.018
compliance = 0.15

[sockets.vaginal_entry]
parent_bone = "SKEL_Pelvis"
anchor_landmark = "pelvis.corridor_entry"
offset_local = [0.0, -0.0720, -0.0295]
rotation_deg = [47.1, 0.0, 0.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.024
min_depth_m = 0.0
max_depth_m = 0.125
sdf_path = "sdfs/vaginal_corridor.bsdf"

[sockets.anal_entry]
parent_bone = "SKEL_Pelvis"
offset_local = [0.0, 0.0785, -0.0458]
rotation_deg = [-1.8, 0.0, 180.0]
proxy_part = "pelvis"
kind = "corridor"
entry_radius_m = 0.017
min_depth_m = 0.0
max_depth_m = 0.105
sdf_path = "sdfs/anal_corridor.bsdf"

[sockets.mouth_entry]
parent_bone = "SKEL_Head"
anchor_landmark = "face.mouth_center"
offset_local = [0.0, -0.0950, 0.0460]
proxy_part = "head"
kind = "corridor"
entry_radius_m = 0.025
min_depth_m = 0.0
max_depth_m = 0.120
sdf_path = "sdfs/head_oral.bsdf"

[[scenes]]
id = "triple_orifice_qa"
display_name = "Simultaneous Vaginal + Anal + Oral QA"
entry_node = "loop"

[[scenes.roles]]
slot = "target"
required = true

[[scenes.roles]]
slot = "vaginal_partner"
required = true

[[scenes.roles]]
slot = "anal_partner"
required = true

[[scenes.roles]]
slot = "oral_partner"
required = true

[[scenes.nodes]]
id = "loop"
duration_sec = 2.0
looping = true

  [scenes.nodes.postures.target]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.vaginal_partner]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.anal_partner]
  posture = "standing"
  anchor_slot = "open_ground"

  [scenes.nodes.postures.oral_partner]
  posture = "standing"
  anchor_slot = "open_ground"

  [[scenes.nodes.contacts]]
  source_role = "vaginal_partner"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "pelvis_probe_vag"
  target_socket = "vaginal_entry"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.125

  [[scenes.nodes.contacts]]
  source_role = "anal_partner"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "pelvis_probe_anal"
  target_socket = "anal_entry"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.105

  [[scenes.nodes.contacts]]
  source_role = "oral_partner"
  target_role = "target"
  kind = "corridor_align"
  source_socket = "oral_probe"
  target_socket = "mouth_entry"
  max_cone_deg = 45.0
  min_depth_m = 0.0
  max_depth_m = 0.120

  [[scenes.nodes.clips]]
  role = "target"
  anim_dict = "test@dp"
  anim_clip = "t"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "vaginal_partner"
  anim_dict = "test@dp"
  anim_clip = "v"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "anal_partner"
  anim_dict = "test@dp"
  anim_clip = "a"
  bone_mask = "full"

  [[scenes.nodes.clips]]
  role = "oral_partner"
  anim_dict = "test@dp"
  anim_clip = "o"
  bone_mask = "full"
"#;
    let dp_pack = parse_manifest_toml(dp_manifest).expect("parse triple-orifice v2 manifest");
    assert!(
        lint_manifest(&dp_pack)
            .iter()
            .all(|i| i.severity != LintSeverity::Error),
        "triple-orifice manifest must lint cleanly"
    );

    let mut bridge = MockBridge::default();
    let skel = SkeletonMetrics::preset_average();
    let h_targ = bridge.spawn_actor(1, TransformPod::IDENTITY, skel, false);
    let h_vag = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::new(0.0, -0.15, 0.0), Quat::from_rotation_z(PI)),
        skel,
        true,
    );
    let h_anal = bridge.spawn_actor(
        3,
        TransformPod::from_glam(Vec3::new(0.0, 0.13, 0.0), Quat::IDENTITY),
        skel,
        false,
    );
    let h_oral = bridge.spawn_actor(
        4,
        TransformPod::from_glam(Vec3::new(0.0, -0.19, 0.0), Quat::from_rotation_z(PI)),
        skel,
        false,
    );

    let mut init_cmds = Vec::new();
    let mut manager = ManifestManager::new(&[dp_pack], &mut init_cmds);
    let mut runner = SceneRunner::new(4);
    runner.set_local_sdf_library(Some(load_custom_body_sdfs("test.epic34.triple-penetration")));

    let mut roles = BTreeMap::new();
    roles.insert("target".into(), h_targ);
    roles.insert("vaginal_partner".into(), h_vag);
    roles.insert("anal_partner".into(), h_anal);
    roles.insert("oral_partner".into(), h_oral);

    let sid = runner
        .start_scene(
            &mut manager,
            hash_canonical_str("test.epic34.triple-penetration:triple_orifice_qa"),
            roles,
            None,
            &mut init_cmds,
        )
        .expect("start triple_orifice_qa");
    bridge.execute_commands(0, &stamp(0, &init_cmds));

    let mut world = WorldSnapshot::with_capacity(6, 64, 2, 2);
    let mut cmds = Vec::new();
    let mut saw_all_three_simultaneous = false;
    let mut peak_vag_depth = 0.0_f32;
    let mut peak_anal_depth = 0.0_f32;
    let mut peak_oral_depth = 0.0_f32;

    for tick in 1u64..=30 {
        bridge.capture_snapshot(tick, &mut world);
        world.delta_sec = 1.0 / 60.0;
        cmds.clear();
        runner.tick(&mut manager, &world, &TestActorCtx, &mut cmds);
        let t_vag = runner.corridor_telemetry_for_pair(sid, h_vag, h_targ, "vaginal_entry");
        let t_anal = runner.corridor_telemetry_for_pair(sid, h_anal, h_targ, "anal_entry");
        let t_oral = runner.corridor_telemetry_for_pair(sid, h_oral, h_targ, "mouth_entry");
        if let (Some(v), Some(a), Some(o)) = (t_vag, t_anal, t_oral) {
            peak_vag_depth = peak_vag_depth.max(v.depth_m);
            peak_anal_depth = peak_anal_depth.max(a.depth_m);
            peak_oral_depth = peak_oral_depth.max(o.depth_m);
            if v.depth_m > 0.01 && a.depth_m > 0.01 && o.depth_m > 0.01 {
                saw_all_three_simultaneous = true;
            }
        }
        bridge.execute_commands(tick, &stamp(tick, &cmds));
    }

    assert!(
        saw_all_three_simultaneous,
        "all 3 corridors (vaginal={peak_vag_depth:.4}m, anal={peak_anal_depth:.4}m, oral={peak_oral_depth:.4}m) must solve simultaneously without clobbering"
    );

    // Verify rectovaginal septum clearance (`>= 10.0 mm`, matching `SEPTUM_MIN_DILATED_MM`)
    // between the real baked vaginal and anal `.bsdf` centerlines at simultaneous peak dilation!
    let sdfs_dir = repo_root()
        .join("showcase/phase1-pocs/custom-body-qa/packs/backlot.poc.custom-body-qa/sdfs");
    let vag_grid = LocalSdfGrid::from_bytes(&std::fs::read(sdfs_dir.join("vaginal_corridor.bsdf")).unwrap()).unwrap();
    let anal_grid = LocalSdfGrid::from_bytes(&std::fs::read(sdfs_dir.join("anal_corridor.bsdf")).unwrap()).unwrap();
    let vag_prof = vag_grid.extract_corridor_profile(
        Vec3::new(0.0, -0.0720, -0.0295),
        (Quat::from_rotation_x(47.1_f32.to_radians()) * Vec3::Y).normalize(),
        0.115,
        8,
    );
    let anal_prof = anal_grid.extract_corridor_profile(
        Vec3::new(0.0, 0.0785, -0.0458),
        (Quat::from_euler(glam::EulerRot::XYZ, (-1.8_f32).to_radians(), 0.0, PI) * Vec3::Y)
            .normalize(),
        0.090,
        8,
    );
    let mut min_septum_wall_mm = f32::INFINITY;
    for vp in &vag_prof {
        for ap in &anal_prof {
            let center_dist = vp.center_local.distance(ap.center_local);
            let wall_clear_mm = (center_dist - vp.lumen_radius_m - ap.lumen_radius_m) * 1000.0;
            min_septum_wall_mm = min_septum_wall_mm.min(wall_clear_mm);
        }
    }
    assert!(
        min_septum_wall_mm >= 10.0,
        "simultaneous vaginal+anal rectovaginal septum clearance ({min_septum_wall_mm:.2} mm) must remain >= 10.0 mm"
    );

    // Clean abort teardown leaves zero leaked state.
    cmds.clear();
    runner.abort_scene(&mut manager, sid, &mut cmds);
    assert!(runner.scene_phase(sid).is_none());
    assert!(
        runner.active_morph_weights().is_empty(),
        "teardown must clear active morph weights"
    );
}
