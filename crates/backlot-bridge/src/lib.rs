//! Engine-agnostic bridge contracts, zero-allocation triple-buffered `WorldSnapshot`,
//! dual-channel wait-free SPSC `CommandQueue`, deterministic trace recorder, and `MockBridge`.

/// Reserved scale-only layer for a persistent actor fit, independent of scene clips.
pub const BODY_PROPORTION_CLIP_HASH: u64 = u64::from_be_bytes(*b"BLFIT001");
/// Reserved mask paired with [BODY_PROPORTION_CLIP_HASH].
pub const BODY_PROPORTION_MASK: u64 = u64::from_be_bytes(*b"BLFITMSK");

pub mod body_loading;
pub mod bones;
pub mod bridge;
pub mod calibration;
pub mod capability;
pub mod command_queue;
pub mod commands;
pub mod core_abi;
pub mod fs_util;
pub mod intercept;
pub mod ipc;
#[cfg(feature = "mock")]
pub mod mock;
pub mod paths;
pub mod perception;
pub mod pose_capture;
pub mod safety_gate;
pub mod snapshot_buffer;
pub mod streaming;
pub mod trace;
pub mod types;
pub mod veh_context;

pub use bones::{
    bone_id_to_name, bone_name_to_id, bone_parent_id, canonical_bone_children,
    default_biped_bones, default_biped_local_bones, extended_bone_children,
    extended_bone_parent_id, is_animation_bone, is_canonical_biped_bone,
    is_canonical_extended_bone, is_canonical_finger_bone, is_canonical_prop_socket,
    is_facial_bone_name, is_known_facial_bone_id, limb_chain_bone_ids, resolve_bone_id,
    retarget_tpose_overrides_to_default_biped, solve_fk_world_bones,
    solve_fk_world_bones_layered, solve_fk_world_bones_with_mode, RetargetLimbSpec,
    RetargetRigProfile, BIPED_V1_PARENTS, KNOWN_FACIAL_BONE_NAMES, PH_L_HAND, PH_R_HAND,
    RAGE9_BIPED_V1_BONES,
    RAGE9_BIPED_V1_EXTENDED_BONES, RAGE9_BIPED_V1_FINGER_BONES, RAGE9_BIPED_V1_PROP_SOCKETS,
    SKEL_L_FINGER00, SKEL_L_FINGER01, SKEL_L_FINGER02, SKEL_L_FINGER10, SKEL_L_FINGER11,
    SKEL_L_FINGER12, SKEL_L_FINGER13, SKEL_L_FINGER20, SKEL_L_FINGER21, SKEL_L_FINGER22,
    SKEL_L_FINGER23, SKEL_L_FINGER30, SKEL_L_FINGER31, SKEL_L_FINGER32, SKEL_L_FINGER33,
    SKEL_L_FINGER40, SKEL_L_FINGER41, SKEL_L_FINGER42, SKEL_L_FINGER43, SKEL_R_FINGER00,
    SKEL_R_FINGER01, SKEL_R_FINGER02, SKEL_R_FINGER10, SKEL_R_FINGER11, SKEL_R_FINGER12,
    SKEL_R_FINGER13, SKEL_R_FINGER20, SKEL_R_FINGER21, SKEL_R_FINGER22, SKEL_R_FINGER23,
    SKEL_R_FINGER30, SKEL_R_FINGER31, SKEL_R_FINGER32, SKEL_R_FINGER33, SKEL_R_FINGER40,
    SKEL_R_FINGER41, SKEL_R_FINGER42, SKEL_R_FINGER43,
};
pub use bridge::{
    AnimDictStatus, BenchStageAnchor, BridgeCapabilities, GameBridge, TestActorCommand,
    TestActorPreset, TestActorStatus, TEST_ACTOR_DEFAULT_DISTANCE_M, TEST_ACTOR_MAX_DISTANCE_M,
    TEST_ACTOR_MIN_DISTANCE_M,
};
pub use capability::{BridgeOp, Capability, CapabilitySet, OpOutcome, OpReport};
pub use safety_gate::{GateState, SafetyGate, SessionProbe};
pub use calibration::{
    CalibratedBone, CalibratedDigitRest, CalibratedHandGeometry, CalibratedPropSocket,
    CalibratedSubSkeleton, EffectorAlignMode, GraspArchetype, PropGeometry, RigCalibration,
    SemanticLandmark, RIG_CALIBRATION_SCHEMA_VERSION,
};
pub use perception::{
    ActorTerrainPerception, ObstacleKind, ObstacleScanEvidence, PerceivedActorDimensions,
    PerceivedAffordance, TerrainContactSample, WorldObstacle, WorldPerceptionProvider,
    WorldPerceptionSnapshot, WorldProbeCounts,
};
pub use command_queue::{
    command_queue_pair, CommandChannel, CommandConsumer, CommandProducer, CommandQueueError,
    QueueTelemetrySnapshot, SceneCommand, StampedCommand,
};
pub use core_abi::{
    BacklotCoreHostV1, CoreHostError, DetourSlotId, FnAttachDetour, FnAttachVeh, FnAttachWndProc,
    FnCoreAbiVersion, FnCoreHeadlessSelfTest, FnCoreInit, FnCoreOnFiberTick,
    FnCorePrepareUnloadOnFiber, FnCoreShutdown, FnDetachDetour, FnGetDetourTarget,
    FnIsProcessGateTripped, FnIsShutdownRequested, FnRequestReload, FnScriptHookWait,
    FnTripProcessGate, BACKLOT_CORE_ABI_VERSION, DETOUR_SLOT_COUNT, HOST_FLAG_HEADLESS_TEST,
    HOST_FLAG_SCRIPTHOOK_FIBER, SYM_CORE_ABI_VERSION, SYM_CORE_HEADLESS_SELF_TEST, SYM_CORE_INIT,
    SYM_CORE_ON_FIBER_TICK, SYM_CORE_PREPARE_UNLOAD_ON_FIBER, SYM_CORE_SHUTDOWN,
};
pub use commands::{
    AnimCommand, CameraInputCommand, CommandDomain, DomainCommandStreams, EconomyCommand,
    EntityCommand, EventsCommand, MenuUiCommand, NativeCommand, PedCommand, VehicleCommand,
    WorldFxCommand,
};
pub use fs_util::{
    backup_generation_path_for, backup_path_for, write_file_atomic, write_file_atomic_with_backup,
    write_file_atomic_with_rolling_backups, DEFAULT_ROLLING_BACKUP_GENERATIONS,
};
pub use intercept::{
    EventInterceptionDecision, EventInterceptionPipeline, EventInterceptionRule,
    EventInterceptionStats, EventSource, InterceptedGameEvent,
};
pub use ipc::{
    decode_ipc_line, encode_ipc_line, DumpKind, LiveActorSummary, LiveCrFrameDofCensus,
    LiveFrameCaptureStatus, LiveLogEntry, LiveNativeArg, LiveNativeCallResult, LiveNativeCallSpec,
    LiveNativeTraceEntry, LivePerfSummary, LivePluginProfileEntry, LiveSessionStatus,
    LiveSkeletonBoneSample, LiveSkeletonInspectResult, LiveStreamDictEntry, LiveStreamingSnapshot,
    LiveStructDiffEntry, LiveWorldSummary, PreExprTestBone, StudioIpcRequest, StudioIpcResponse,
    DEFAULT_STUDIO_IPC_PORT, MAX_IPC_LINE_BYTES,
};
#[cfg(feature = "mock")]
pub use mock::{MockBridge, MockProbeSurface};
pub use paths::BacklotPaths;
pub use snapshot_buffer::{triple_buffered_snapshot, SnapshotReader, SnapshotWriter};
pub use streaming::{
    ResourceStreamLedger, StreamResourceEntry, StreamResourceKey, StreamResourceKind,
    StreamResourceStatus,
};
pub use trace::{diff_traces, TraceDivergence, TraceFrame, TraceRecorder};
pub use types::{
    hash_canonical_str, is_closed_loop_procedural_clip_hash, is_pre_expr_ik_clip_hash, joaat,
    quantize_mm_5, PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_CLIP_NAME, PRE_EXPR_IK_MASK_HASH,
    PRE_EXPR_IK_MASK_NAME,
    ActorSnapshot, ActorStateFlags, AnatomyIdentityKey, AnchorSnapshot, AnimClipHash,
    AnimDictHash, AttachedPropSnapshot, BodyBuild, BonePoseOverride, EntityHandle,
    EnvironmentTelemetrySnapshot, GarmentActionKind, GarmentSlotId, InternedId, LimbSlot,
    PoliceBoloSnapshot, ProbeEntityKind, RegionId, SceneInstanceId, SkeletonHash,
    SkeletonMetrics, SpatialClearance, SurfaceHit, TickId, TransformPod, VehicleSnapshot,
    WearableFlags, WitnessEvent, WorldProbeHit, WorldProbeMask, WorldProbeRequest,
    WorldProbeShape, WorldSnapshot,
};
pub use veh_context::{
    active_veh_plugin_hash, enter_plugin_veh_scope, register_veh_plugin_name,
    resolve_veh_plugin_name, thread_active_veh_plugin_hash, ActivePluginBreadcrumbGuard,
    MAX_VEH_PLUGIN_NAMES,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_hash_quantizes_to_5mm_buckets_and_distinguishes_heights() {
        let a = SkeletonMetrics::from_measurements_mm(951, 1461, 1781, 451, 441, 24);
        let b = SkeletonMetrics::from_measurements_mm(949, 1459, 1779, 449, 439, 26);
        assert_eq!(a.hash, b.hash, "sub-2mm jitter must map to identical bucket");

        let short = SkeletonMetrics::preset_5ft0();
        let tall = SkeletonMetrics::preset_6ft5();
        assert_ne!(short.hash, tall.hash);
    }

    #[test]
    fn triple_buffer_reuses_allocations_and_publishes_latest() {
        let (mut writer, mut reader) = triple_buffered_snapshot(16, 64, 8, 8);
        assert!(!reader.refresh());

        writer.write_and_publish(|snap| {
            snap.tick = 1;
            snap.wanted_level = 2;
        });
        assert!(reader.refresh());
        reader.with_snapshot(|snap| {
            assert_eq!(snap.tick, 1);
            assert_eq!(snap.wanted_level, 2);
            assert!(snap.actors.capacity() >= 16);
        });
        assert!(!reader.refresh(), "second refresh without new write returns false");
    }

    #[test]
    fn dual_channel_queue_separates_lifecycle_and_per_frame_backpressure() {
        let (mut prod, mut cons) = command_queue_pair(2, 1);
        let actor = EntityHandle::new(1, 1);

        // Fill per-frame queue (cap 1), second push drops cleanly without failing lifecycle.
        prod.push(
            1,
            SceneCommand::SetPelvisOffset {
                actor,
                delta_world: [0.0, 0.0, -0.05],
                weight: 1.0,
            },
        )
        .unwrap();
        prod.push(
            1,
            SceneCommand::SetPelvisOffset {
                actor,
                delta_world: [0.0, 0.0, -0.06],
                weight: 1.0,
            },
        )
        .unwrap();
        assert_eq!(prod.telemetry_snapshot().dropped_per_frame, 1);

        // Lifecycle queue still accepts guaranteed restore commands.
        prod.push(
            1,
            SceneCommand::RestoreActorAppearance { actor, scene: 42 },
        )
        .unwrap();

        let mut drained = Vec::new();
        assert_eq!(cons.drain_into(&mut drained), 2);
        // Lifecycle executes strictly before PerFrame.
        assert_eq!(drained[0].command.channel(), CommandChannel::Lifecycle);
        assert_eq!(drained[1].command.channel(), CommandChannel::PerFrame);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_bridge_tracks_streaming_stale_handles_and_deterministic_traces() {
        let run_scenario = || {
            let mut bridge = MockBridge::default();
            bridge.enable_trace_recording();
            let a = bridge.spawn_actor(101, TransformPod::IDENTITY, SkeletonMetrics::preset_5ft0(), true);
            let b = bridge.spawn_actor(202, TransformPod::IDENTITY, SkeletonMetrics::preset_6ft5(), false);

            let dict = hash_canonical_str("acme@cqc@wall");
            let mut snap = WorldSnapshot::with_capacity(8, 32, 4, 4);

            bridge.capture_snapshot(1, &mut snap);
            let dropped = bridge.execute_commands(
                1,
                &[
                    StampedCommand {
                        issued_tick: 1,
                        command: SceneCommand::RequestAnimDict { dict },
                    },
                    StampedCommand {
                        issued_tick: 1,
                        command: SceneCommand::SnapshotActorAppearance { actor: a, scene: 1 },
                    },
                ],
            );
            assert_eq!(dropped, 0);
            assert_eq!(bridge.anim_dict_status(dict), AnimDictStatus::Loading);

            // Despawn actor B and verify stale command is safely counted and dropped.
            assert!(bridge.despawn_actor(b));
            bridge.capture_snapshot(2, &mut snap);
            assert_eq!(bridge.anim_dict_status(dict), AnimDictStatus::Loaded);

            let dropped = bridge.execute_commands(
                2,
                &[
                    StampedCommand {
                        issued_tick: 2,
                        command: SceneCommand::SetGazeTarget {
                            actor: b,
                            target_world: [0.0, 0.0, 1.7],
                            weight: 1.0,
                        },
                    },
                    StampedCommand {
                        issued_tick: 2,
                        command: SceneCommand::RestoreActorAppearance { actor: a, scene: 1 },
                    },
                    StampedCommand {
                        issued_tick: 2,
                        command: SceneCommand::ReleaseAnimDict { dict },
                    },
                ],
            );
            assert_eq!(dropped, 1);
            assert_eq!(bridge.loaded_dict_count(), 0);
            assert_eq!(bridge.unclosed_appearance_snapshots(), 0);

            let mut buf = Vec::new();
            bridge.trace_recorder().unwrap().write_jsonl(&mut buf).unwrap();
            TraceRecorder::read_jsonl(buf.as_slice()).unwrap()
        };

        let trace_a = run_scenario();
        let trace_b = run_scenario();
        assert!(diff_traces(&trace_a, &trace_b).is_empty());
    }

    #[cfg(feature = "mock")]
    #[test]
    fn torso_depth_loaded_dicts_and_slope_clearance_work() {
        let slim = SkeletonMetrics::preset_average().with_torso_depth_mm(202);
        let bulky = SkeletonMetrics::preset_average().with_torso_depth_mm(262);
        assert_eq!(slim.torso_depth_mm, 200);
        assert_eq!(bulky.torso_depth_mm, 260);
        assert_ne!(slim.hash, bulky.hash);

        let mut bridge = MockBridge::default();
        let dict = hash_canonical_str("acme@test@dict");
        let mut snap = WorldSnapshot::with_capacity(4, 16, 2, 2);
        bridge.execute_commands(
            1,
            &[StampedCommand {
                issued_tick: 1,
                command: SceneCommand::RequestAnimDict { dict },
            }],
        );
        bridge.capture_snapshot(2, &mut snap);
        assert!(snap.loaded_anim_dicts.contains(&dict));

        let flat = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.65, 15.0, &[]);
        assert!(flat.clear && flat.ground_slope_deg < 0.5);

        // 25-degree slope should fail a 15-degree max_slope_deg check.
        let rad = 25.0f32.to_radians();
        bridge.set_ground_normal([rad.sin(), 0.0, rad.cos()]);
        let steep = bridge.check_spatial_clearance([0.0, 0.0, 0.0], 0.65, 15.0, &[]);
        assert!(!steep.clear && steep.ground_slope_deg > 24.0);
    }

    #[test]
    fn cinematic_camera_commands_route_to_expected_channels() {
        let preset = hash_canonical_str("camera_preset_over_shoulder");
        let set_cmd = SceneCommand::SetCinematicCamera {
            scene: 7,
            preset,
            focus_world: [1.0, 2.0, 1.5],
            desired_offset: [0.6, -2.2, 0.4],
            fov_deg: 48.0,
            blend_sec: 0.35,
            spring_arm_collision: true,
        };
        let clear_cmd = SceneCommand::ClearCinematicCamera {
            scene: 7,
            blend_out_sec: 0.4,
        };
        assert_eq!(set_cmd.channel(), CommandChannel::PerFrame);
        assert_eq!(clear_cmd.channel(), CommandChannel::Lifecycle);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_bridge_tracks_and_clears_active_cameras() {
        let mut bridge = MockBridge::default();
        assert_eq!(bridge.active_camera_count(), 0);

        let preset = hash_canonical_str("camera_preset_two_shot");
        let dropped = bridge.execute_commands(
            1,
            &[
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetCinematicCamera {
                        scene: 11,
                        preset,
                        focus_world: [0.0, 0.0, 1.2],
                        desired_offset: [1.5, -1.5, 0.5],
                        fov_deg: 50.0,
                        blend_sec: 0.25,
                        spring_arm_collision: true,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetCinematicCamera {
                        scene: 12,
                        preset,
                        focus_world: [3.0, 0.0, 1.2],
                        desired_offset: [1.0, -2.0, 0.5],
                        fov_deg: 45.0,
                        blend_sec: 0.3,
                        spring_arm_collision: false,
                    },
                },
            ],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.active_camera_count(), 2);

        let dropped = bridge.execute_commands(
            2,
            &[
                StampedCommand {
                    issued_tick: 2,
                    command: SceneCommand::ClearCinematicCamera {
                        scene: 11,
                        blend_out_sec: 0.3,
                    },
                },
                StampedCommand {
                    issued_tick: 2,
                    command: SceneCommand::ClearCinematicCamera {
                        scene: 99,
                        blend_out_sec: 0.3,
                    },
                },
            ],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.active_camera_count(), 1);

        let dropped = bridge.execute_commands(
            3,
            &[StampedCommand {
                issued_tick: 3,
                command: SceneCommand::ClearCinematicCamera {
                    scene: 12,
                    blend_out_sec: 0.2,
                },
            }],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.active_camera_count(), 0);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_bridge_despawn_cleans_up_state_and_restore_closes_appearance_snapshot() {
        let mut bridge = MockBridge::default();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let b = bridge.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        let scene = 77;

        let dropped = bridge.execute_commands(
            1,
            &[
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SnapshotActorAppearance { actor: a, scene },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetAmbientAiLock {
                        actor: a,
                        locked: true,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::SetPairwiseNoCollision {
                        a,
                        b,
                        suppress: true,
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::NavigateToAnchor {
                        actor: a,
                        target_world: [5.0, 0.0, 0.0],
                        heading_rad: 0.0,
                        stop_radius_m: 0.2,
                        speed_mps: 1.5,
                    },
                },
            ],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.unclosed_appearance_snapshots(), 1);
        assert_eq!(bridge.ai_locked_count(), 1);
        assert_eq!(bridge.active_collision_suppressions(), 1);

        // Despawn actor A mid-scene; AI lock, nav, and pairwise collision suppression are cleaned up.
        assert!(bridge.despawn_actor(a));
        assert_eq!(bridge.ai_locked_count(), 0);
        assert_eq!(bridge.active_collision_suppressions(), 0);

        // RestoreActorAppearance still closes the tracked appearance snapshot while counting stale.
        let dropped = bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: SceneCommand::RestoreActorAppearance { actor: a, scene },
            }],
        );
        assert_eq!(dropped, 1);
        assert_eq!(bridge.unclosed_appearance_snapshots(), 0);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_bridge_drops_stale_set_cinematic_camera_after_clear() {
        let mut bridge = MockBridge::default();
        let preset = hash_canonical_str("camera_preset_two_shot");
        let scene = 42;

        let make_set = |issued_tick| StampedCommand {
            issued_tick,
            command: SceneCommand::SetCinematicCamera {
                scene,
                preset,
                focus_world: [0.0, 0.0, 1.2],
                desired_offset: [1.5, -1.5, 0.5],
                fov_deg: 50.0,
                blend_sec: 0.25,
                spring_arm_collision: true,
            },
        };

        let dropped = bridge.execute_commands(
            5,
            &[
                StampedCommand {
                    issued_tick: 5,
                    command: SceneCommand::ClearCinematicCamera {
                        scene,
                        blend_out_sec: 0.3,
                    },
                },
                make_set(4),
                make_set(5),
            ],
        );
        assert_eq!(dropped, 2);
        assert_eq!(bridge.active_camera_count(), 0);

        // A strictly newer tick re-enables the camera cleanly.
        assert_eq!(bridge.execute_commands(6, &[make_set(6)]), 0);
        assert_eq!(bridge.active_camera_count(), 1);
    }

    #[test]
    fn canonical_bone_registry_and_limb_chains() {
        assert_eq!(RAGE9_BIPED_V1_BONES.len(), 22);
        for &(name, id) in RAGE9_BIPED_V1_BONES {
            assert_eq!(bone_name_to_id(name), Some(id));
            assert_eq!(bone_id_to_name(id), Some(name));
        }
        assert_eq!(bone_name_to_id("SKEL_NonExistent"), None);
        assert_eq!(bone_id_to_name(65535), None);

        assert_eq!(limb_chain_bone_ids(LimbSlot::LeftHand), (45509, 61163, 18905));
        assert_eq!(limb_chain_bone_ids(LimbSlot::RightHand), (40269, 28252, 57005));
        assert_eq!(limb_chain_bone_ids(LimbSlot::LeftFoot), (58271, 63931, 14201));
        assert_eq!(limb_chain_bone_ids(LimbSlot::RightFoot), (51826, 36864, 52301));
    }

    #[test]
    fn default_biped_bones_rotates_offsets_and_orientations_into_world_space() {
        let skel = SkeletonMetrics::preset_average();
        let identity_bones = default_biped_bones(TransformPod::IDENTITY, skel);
        assert_eq!(identity_bones.len(), 22);

        let yaw_90 = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
        let root_pos = glam::Vec3::new(10.0, -5.0, 2.0);
        let rotated_root = TransformPod::from_glam(root_pos, yaw_90);
        let rotated_bones = default_biped_bones(rotated_root, skel);
        assert_eq!(rotated_bones.len(), 22);

        let r_hand_local = identity_bones
            .iter()
            .find(|(id, _)| *id == 57005)
            .unwrap()
            .1;
        let r_hand_world = rotated_bones
            .iter()
            .find(|(id, _)| *id == 57005)
            .unwrap()
            .1;

        let expected_pos = root_pos + yaw_90 * r_hand_local.position_vec3();
        assert!((r_hand_world.position_vec3() - expected_pos).length() < 1e-5);
        assert!(r_hand_world.rotation_quat().dot(yaw_90).abs() > 0.9999);

        // Canonical z_up_rh (-Y forward, +X left, -X right) assertions on identity pose.
        let find_pos = |name: &str| -> glam::Vec3 {
            let id = bone_name_to_id(name).unwrap();
            identity_bones
                .iter()
                .find(|(bid, _)| *bid == id)
                .unwrap()
                .1
                .position_vec3()
        };
        assert!(find_pos("SKEL_L_Clavicle").x > 0.0);
        assert!(find_pos("SKEL_R_Clavicle").x < 0.0);
        assert!(find_pos("SKEL_L_UpperArm").x > 0.0);
        assert!(find_pos("SKEL_R_UpperArm").x < 0.0);
        assert!(find_pos("SKEL_L_Hand").x > 0.0 && find_pos("SKEL_L_Hand").y < 0.0);
        assert!(find_pos("SKEL_R_Hand").x < 0.0 && find_pos("SKEL_R_Hand").y < 0.0);
        assert!(find_pos("SKEL_L_Forearm").y > 0.0 && find_pos("SKEL_R_Forearm").y > 0.0);
        assert!(find_pos("SKEL_L_Thigh").x > 0.0);
        assert!(find_pos("SKEL_R_Thigh").x < 0.0);
        assert!(find_pos("SKEL_L_Calf").x > 0.0 && find_pos("SKEL_L_Calf").y < 0.0);
        assert!(find_pos("SKEL_R_Calf").x < 0.0 && find_pos("SKEL_R_Calf").y < 0.0);
        assert!(find_pos("SKEL_L_Foot").x > 0.0 && find_pos("SKEL_R_Foot").x < 0.0);
    }

    #[test]
    fn skeleton_metrics_limb_radii_proportional_torso_and_asymmetric_anterior_posterior() {
        let avg = SkeletonMetrics::preset_average();
        let heavy = SkeletonMetrics::preset_heavy();
        let muscular = SkeletonMetrics::preset_muscular();

        assert!(avg.arm_radius_mm > 0 && avg.thigh_radius_mm > avg.arm_radius_mm);
        assert_eq!(
            avg.limb_radius_mm,
            quantize_mm_5(((avg.arm_radius_mm as u32 + avg.thigh_radius_mm as u32) / 2) as u16)
        );
        assert_ne!(
            avg.hash,
            avg.with_limb_radii_mm(avg.arm_radius_mm + 15, avg.thigh_radius_mm).hash
        );

        // with_torso_depth_mm scales chest and belly proportionally rather than clobbering.
        let scaled_musc = muscular.with_torso_depth_mm(320);
        assert_eq!(scaled_musc.torso_depth_mm, 320);
        assert!(
            scaled_musc.chest_depth_mm > scaled_musc.belly_depth_mm,
            "muscular chest ({}) must remain deeper than belly ({}) after scaling",
            scaled_musc.chest_depth_mm,
            scaled_musc.belly_depth_mm
        );
        let scaled_heavy = heavy.with_torso_depth_mm(300);
        assert_eq!(scaled_heavy.torso_depth_mm, 300);
        assert!(
            scaled_heavy.belly_depth_mm > scaled_heavy.chest_depth_mm,
            "heavy belly ({}) must remain deeper than chest ({}) after scaling",
            scaled_heavy.belly_depth_mm,
            scaled_heavy.chest_depth_mm
        );

        // Asymmetric anterior/posterior placement & sum invariant.
        for (name, _) in RAGE9_BIPED_V1_BONES {
            for skel in [avg, heavy, muscular, SkeletonMetrics::preset_skinny()] {
                assert_eq!(
                    skel.region_anterior_mm(Some(name)) + skel.region_posterior_mm(Some(name)),
                    skel.region_depth_mm(Some(name)),
                    "anterior + posterior must equal total depth for {name}"
                );
            }
        }
        let avg_ant = avg.region_anterior_mm(Some("SKEL_Spine1"));
        let avg_post = avg.region_posterior_mm(Some("SKEL_Spine1"));
        assert!(avg_ant > avg_post * 2, "baseline spine ~70% anterior / ~30% posterior");

        let heavy_ant_delta = heavy.region_anterior_mm(Some("SKEL_Spine1")) - avg_ant;
        let heavy_post_delta = heavy.region_posterior_mm(Some("SKEL_Spine1")) - avg_post;
        assert!(
            heavy_ant_delta > heavy_post_delta * 3,
            "heavy belly growth must be ~80% anterior ({heavy_ant_delta}mm) vs ~20% posterior ({heavy_post_delta}mm)"
        );

        // Hierarchy checks.
        assert!(is_canonical_biped_bone(bones::SKEL_R_HAND));
        assert!(!is_canonical_biped_bone(9999));
        assert!(canonical_bone_children(bones::SKEL_SPINE3).contains(&bones::SKEL_L_CLAVICLE));
    }

    #[test]
    fn pose_override_and_prop_commands_route_to_expected_channels() {
        let actor = EntityHandle::new(1, 1);
        let pose_cmd = SceneCommand::ApplyBonePoseOverrides {
            actor,
            clip_hash: 123,
            bone_mask: 456,
            additive: false,
            weight: 1.0,
            overrides: vec![BonePoseOverride {
                bone_id: 31086,
                local_translation: None,
                local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
                local_scale: None,
                weight: 1.0,
            }],
        };
        let attach_cmd = SceneCommand::AttachProp {
            actor,
            scene: 1,
            prop_model_hash: 999,
            bone_id: 57005,
            offset_local: [0.05, 0.0, 0.0],
            rotation_local_euler_deg: [0.0, 90.0, 0.0],
        };
        let detach_cmd = SceneCommand::DetachProp {
            actor,
            scene: 1,
            prop_model_hash: 999,
        };

        assert_eq!(pose_cmd.channel(), CommandChannel::PerFrame);
        assert_eq!(attach_cmd.channel(), CommandChannel::Lifecycle);
        assert_eq!(detach_cmd.channel(), CommandChannel::Lifecycle);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_bridge_tracks_pose_overrides_props_and_despawn_cleanup() {
        let mut bridge = MockBridge::default();
        let a = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let mut snap = WorldSnapshot::with_capacity(4, 32, 0, 0);
        bridge.capture_snapshot(1, &mut snap);
        assert_eq!(snap.bones_for(&snap.actors[0]).len(), 22);

        let overrides = vec![BonePoseOverride {
            bone_id: 57005,
            local_translation: Some([0.0, 0.0, 0.05]),
            local_rotation: Some([0.0, 0.0, 0.0, 1.0]),
            local_scale: None,
            weight: 0.85,
        }];
        let dropped = bridge.execute_commands(
            1,
            &[
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::ApplyBonePoseOverrides {
                        actor: a,
                        clip_hash: 10,
                        bone_mask: 20,
                        additive: false,
                        weight: 0.85,
                        overrides: overrides.clone(),
                    },
                },
                StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::AttachProp {
                        actor: a,
                        scene: 7,
                        prop_model_hash: 888,
                        bone_id: 57005,
                        offset_local: [0.0, 0.0, 0.0],
                        rotation_local_euler_deg: [0.0, 0.0, 0.0],
                    },
                },
            ],
        );
        assert_eq!(dropped, 0);
        assert_eq!(bridge.pose_override_apply_count(), 1);
        assert_eq!(bridge.last_pose_overrides(a), Some(overrides.as_slice()));
        assert_eq!(bridge.active_prop_count(), 1);

        // Zero weight clears last_pose_overrides without incrementing apply count.
        bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: a,
                    clip_hash: 10,
                    bone_mask: 20,
                    additive: false,
                    weight: 0.0,
                    overrides: overrides.clone(),
                },
            }],
        );
        assert_eq!(bridge.pose_override_apply_count(), 1);
        assert_eq!(bridge.last_pose_overrides(a), None);

        // Re-apply overrides then despawn actor to verify cleanup of active_props and last_pose_overrides.
        bridge.execute_commands(
            3,
            &[StampedCommand {
                issued_tick: 3,
                command: SceneCommand::ApplyBonePoseOverrides {
                    actor: a,
                    clip_hash: 10,
                    bone_mask: 20,
                    additive: false,
                    weight: 1.0,
                    overrides,
                },
            }],
        );
        assert_eq!(bridge.pose_override_apply_count(), 2);
        assert!(bridge.last_pose_overrides(a).is_some());
        assert!(bridge.despawn_actor(a));
        assert_eq!(bridge.active_prop_count(), 0);
        assert_eq!(bridge.last_pose_overrides(a), None);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn police_bolo_recognition_drops_when_removing_hat_glasses_or_mask() {
        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        assert!(bridge.set_actor_wearables(player, WearableFlags::HAT | WearableFlags::GLASSES));
        assert!(bridge.record_police_sighting(player));

        let mut snap = WorldSnapshot::with_capacity(2, 32, 1, 1);
        bridge.capture_snapshot(1, &mut snap);
        assert!(snap.police_bolo.active);
        assert!((snap.police_bolo.recognition_confidence - 1.0).abs() < 1e-5);

        // Removing hat drops recognition confidence.
        bridge.execute_commands(
            2,
            &[StampedCommand {
                issued_tick: 2,
                command: SceneCommand::SetWearableProp {
                    actor: player,
                    wearable: WearableFlags::HAT,
                    equipped: false,
                    prop_hash: 0,
                },
            }],
        );
        bridge.capture_snapshot(2, &mut snap);
        let after_hat = snap.police_bolo.recognition_confidence;
        assert!(after_hat < 0.85, "removing hat must reduce BOLO recognition: {after_hat}");

        // Removing glasses drops recognition confidence further.
        bridge.execute_commands(
            3,
            &[StampedCommand {
                issued_tick: 3,
                command: SceneCommand::SetWearableProp {
                    actor: player,
                    wearable: WearableFlags::GLASSES,
                    equipped: false,
                    prop_hash: 0,
                },
            }],
        );
        bridge.capture_snapshot(3, &mut snap);
        assert!(
            snap.police_bolo.recognition_confidence < after_hat,
            "removing glasses must reduce BOLO recognition further"
        );

        // If police only saw a masked suspect, removing the mask drops recognition sharply.
        assert!(bridge.set_actor_wearables(player, WearableFlags::MASK));
        assert!(bridge.record_police_sighting(player));
        assert!(bridge.set_actor_wearables(player, WearableFlags::empty()));
        bridge.capture_snapshot(4, &mut snap);
        assert!(snap.police_bolo.recognition_confidence <= 0.25);
    }

    #[cfg(feature = "mock")]
    #[test]
    fn vehicles_lethal_interception_and_bidirectional_pacify_work() {
        let mut bridge = MockBridge::default();
        let player = bridge.spawn_actor(1, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), true);
        let guard = bridge.spawn_actor(2, TransformPod::IDENTITY, SkeletonMetrics::preset_average(), false);
        bridge.set_actor_flags(guard, ActorStateFlags::IN_COMBAT);

        let car = bridge.spawn_vehicle(0xCAFE, hash_canonical_str("sedan"), TransformPod::IDENTITY, 4);
        assert!(bridge.set_actor_vehicle_seat(player, Some((car, -1))));
        assert!(bridge.record_police_sighting(player));
        bridge.set_game_clock_sec(3600.0);

        let mut snap = WorldSnapshot::with_capacity(8, 16, 4, 4);
        bridge.capture_snapshot(1, &mut snap);
        assert!(snap.game_clock_sec >= 3600.0 && (snap.game_clock_sec - 3600.0).abs() < 0.05);
        assert_eq!(snap.vehicles.len(), 1);
        assert_eq!(snap.vehicles[0].occupants, vec![(-1, player)]);
        assert_eq!(snap.police_bolo.described_vehicle_hash, 0xCAFE);

        // Enable lethal interception and apply lethal damage -> clamped to floor + LETHAL_PENDING.
        bridge.execute_commands(
            2,
            &[
                StampedCommand {
                    issued_tick: 2,
                    command: SceneCommand::SetLethalInterception {
                        actor: player,
                        enabled: true,
                        floor_health_norm: 0.1,
                    },
                },
                StampedCommand {
                    issued_tick: 2,
                    command: SceneCommand::SetBidirectionalPacify {
                        a: player,
                        b: guard,
                        pacified: true,
                        clear_combat: true,
                    },
                },
            ],
        );
        assert!(bridge.apply_damage(player, 2.5));
        assert!(bridge.is_pacified(player, guard));
        assert!(bridge.is_pacified(guard, player));

        bridge.capture_snapshot(3, &mut snap);
        let p_snap = snap.actors.iter().find(|a| a.handle == player).unwrap();
        let g_snap = snap.actors.iter().find(|a| a.handle == guard).unwrap();
        assert!((p_snap.health_norm - 0.1).abs() < 1e-5);
        assert!(p_snap.flags.contains(ActorStateFlags::LETHAL_PENDING));
        assert!(!p_snap.flags.contains(ActorStateFlags::DEAD));
        assert!(!g_snap.flags.contains(ActorStateFlags::IN_COMBAT));
    }

    #[test]
    fn fk_preserves_rest_limb_lengths_across_5ft0_and_6ft5_and_updates_mock_bridge() {
        use glam::Quat;

        assert_eq!(BIPED_V1_PARENTS.len(), 22);
        assert_eq!(bone_parent_id(bones::SKEL_ROOT), None);
        assert_eq!(bone_parent_id(bones::SKEL_PELVIS), Some(bones::SKEL_ROOT));
        assert_eq!(bone_parent_id(bones::SKEL_R_HAND), Some(bones::SKEL_R_FOREARM));
        assert_eq!(bone_parent_id(65535), None);

        // Verify topological parent-before-child ordering and inverse match with canonical_bone_children.
        for (idx, &(id, parent)) in BIPED_V1_PARENTS.iter().enumerate() {
            assert_eq!(bone_parent_id(id), parent);
            if let Some(pid) = parent {
                let p_idx = BIPED_V1_PARENTS.iter().position(|&(bid, _)| bid == pid).unwrap();
                assert!(p_idx < idx, "parent {pid} must precede child {id}");
                assert!(canonical_bone_children(pid).contains(&id));
            }
        }

        // Empty FK matches default_biped_bones identically across rotated root.
        let root = TransformPod::from_glam(
            glam::Vec3::new(1.5, -2.0, 0.5),
            Quat::from_rotation_z(0.85),
        );
        for skel in [SkeletonMetrics::preset_5ft0(), SkeletonMetrics::preset_6ft5()] {
            let local = default_biped_local_bones(skel);
            assert_eq!(local.len(), 22);
            let direct = default_biped_bones(root, skel);
            let fk_rest = solve_fk_world_bones(root, skel, &[]);
            assert_eq!(fk_rest.len(), 22);
            for i in 0..22 {
                assert_eq!(direct[i].0, fk_rest[i].0);
                let diff = (direct[i].1.position_vec3() - fk_rest[i].1.position_vec3()).length();
                assert!(diff < 1e-5, "FK rest mismatch at bone {}: {diff}", direct[i].0);
            }

            // Rotation-only overrides preserve exact segment lengths on both 5'0" and 6'5".
            let rot_overrides = vec![
                BonePoseOverride {
                    bone_id: bones::SKEL_SPINE2,
                    local_translation: None,
                    local_rotation: Some(Quat::from_rotation_x(0.35).to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: bones::SKEL_R_UPPER_ARM,
                    local_translation: None,
                    local_rotation: Some(Quat::from_rotation_x(-0.85).to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: bones::SKEL_R_FOREARM,
                    local_translation: None,
                    local_rotation: Some(Quat::from_rotation_x(-0.65).to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: bones::SKEL_L_THIGH,
                    local_translation: None,
                    local_rotation: Some(Quat::from_rotation_x(-0.70).to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
                BonePoseOverride {
                    bone_id: bones::SKEL_L_CALF,
                    local_translation: None,
                    local_rotation: Some(Quat::from_rotation_x(0.90).to_array()),
                    local_scale: None,
                    weight: 1.0,
                },
            ];
            let posed = solve_fk_world_bones(root, skel, &rot_overrides);
            let pos = |bones: &[(u16, TransformPod)], id: u16| {
                bones.iter().find(|(bid, _)| *bid == id).unwrap().1.position_vec3()
            };
            let pairs = [
                (bones::SKEL_R_UPPER_ARM, bones::SKEL_R_FOREARM),
                (bones::SKEL_R_FOREARM, bones::SKEL_R_HAND),
                (bones::SKEL_L_THIGH, bones::SKEL_L_CALF),
                (bones::SKEL_L_CALF, bones::SKEL_L_FOOT),
            ];
            for (p_id, c_id) in pairs {
                let rest_len = (pos(&fk_rest, c_id) - pos(&fk_rest, p_id)).length();
                let posed_len = (pos(&posed, c_id) - pos(&posed, p_id)).length();
                assert!(
                    (rest_len - posed_len).abs() < 1e-4,
                    "bone segment {p_id}->{c_id} length changed: rest={rest_len} posed={posed_len}"
                );
            }

            // Additive mode composes rotations smoothly without squashing lengths.
            let additive = solve_fk_world_bones_with_mode(root, skel, &rot_overrides, true, 0.5);
            let add_arm_len =
                (pos(&additive, bones::SKEL_R_HAND) - pos(&additive, bones::SKEL_R_FOREARM)).length();
            let rest_arm_len =
                (pos(&fk_rest, bones::SKEL_R_HAND) - pos(&fk_rest, bones::SKEL_R_FOREARM)).length();
            assert!((add_arm_len - rest_arm_len).abs() < 1e-4);
        }

        #[cfg(feature = "mock")]
        {
            let mut bridge = MockBridge::default();
            let actor = bridge.spawn_actor(
                9,
                TransformPod::IDENTITY,
                SkeletonMetrics::preset_average(),
                false,
            );
            let mut snap = WorldSnapshot::with_capacity(2, 32, 0, 0);
            bridge.capture_snapshot(1, &mut snap);
            let rest_hand = snap
                .bones_for(&snap.actors[0])
                .iter()
                .find(|(id, _)| *id == bones::SKEL_R_HAND)
                .unwrap()
                .1
                .position_vec3();

            let ov = vec![BonePoseOverride {
                bone_id: bones::SKEL_R_UPPER_ARM,
                local_translation: None,
                local_rotation: Some(Quat::from_rotation_x(-1.2).to_array()),
                local_scale: None,
                weight: 1.0,
            }];
            bridge.execute_commands(
                1,
                &[StampedCommand {
                    issued_tick: 1,
                    command: SceneCommand::ApplyBonePoseOverrides {
                        actor,
                        clip_hash: 7,
                        bone_mask: 8,
                        additive: false,
                        weight: 1.0,
                        overrides: ov,
                    },
                }],
            );
            bridge.capture_snapshot(2, &mut snap);
            let posed_hand = snap
                .bones_for(&snap.actors[0])
                .iter()
                .find(|(id, _)| *id == bones::SKEL_R_HAND)
                .unwrap()
                .1
                .position_vec3();
            assert!(
                (posed_hand - rest_hand).length() > 0.20,
                "MockBridge ApplyBonePoseOverrides must update actor.bones via FK"
            );
        }
    }

    #[test]
    fn resolve_bone_id_matches_canonical_and_python_extra_bone_hashes() {
        for &(name, expected_id) in RAGE9_BIPED_V1_EXTENDED_BONES {
            assert_eq!(resolve_bone_id(name), expected_id);
        }

        // Exact parity with `tools/blender/backlot_export.py::resolve_bclip_bone_id`.
        let jaw = resolve_bone_id("FACIAL_jaw");
        let finger = resolve_bone_id("SKEL_L_Finger11");
        let ph_r = resolve_bone_id("PH_R_Hand");
        assert_eq!(jaw, 28589);
        assert_eq!(finger, SKEL_L_FINGER11);
        assert_eq!(ph_r, PH_R_HAND);
        assert_eq!(resolve_bone_id("FACIAL_jaw"), jaw);
        assert_eq!(resolve_bone_id("SKEL_L_Finger11"), finger);

        for extra in [
            "FACIAL_jaw",
            "FACIAL_lipUpper",
            "SKEL_R_Toe0",
            "MH_L_Elbow",
        ] {
            let id = resolve_bone_id(extra);
            assert_ne!(id, 0, "custom bone `{extra}` must not collide with SKEL_ROOT (0)");
            assert!(
                !is_canonical_extended_bone(id),
                "custom bone `{extra}` id {id} must not collide with canonical extended bones"
            );
        }
    }
}
