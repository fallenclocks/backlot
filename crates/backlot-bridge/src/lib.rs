//! Engine-agnostic bridge contracts, zero-allocation triple-buffered `WorldSnapshot`,
//! dual-channel wait-free SPSC `CommandQueue`, deterministic trace recorder, and `MockBridge`.

pub mod bones;
pub mod bridge;
pub mod command_queue;
pub mod fs_util;
pub mod ipc;
#[cfg(feature = "mock")]
pub mod mock;
pub mod paths;
pub mod snapshot_buffer;
pub mod trace;
pub mod types;

pub use bones::{
    bone_id_to_name, bone_name_to_id, default_biped_bones, limb_chain_bone_ids,
    RAGE9_BIPED_V1_BONES,
};
pub use bridge::{AnimDictStatus, BridgeCapabilities, GameBridge};
pub use command_queue::{
    command_queue_pair, CommandChannel, CommandConsumer, CommandProducer, CommandQueueError,
    QueueTelemetrySnapshot, SceneCommand, StampedCommand,
};
pub use fs_util::{backup_path_for, write_file_atomic, write_file_atomic_with_backup};
pub use ipc::{
    decode_ipc_line, encode_ipc_line, DumpKind, LiveActorSummary, LivePluginProfileEntry,
    LiveSessionStatus, LiveWorldSummary, StudioIpcRequest, StudioIpcResponse,
    DEFAULT_STUDIO_IPC_PORT, MAX_IPC_LINE_BYTES,
};
#[cfg(feature = "mock")]
pub use mock::MockBridge;
pub use paths::BacklotPaths;
pub use snapshot_buffer::{triple_buffered_snapshot, SnapshotReader, SnapshotWriter};
pub use trace::{diff_traces, TraceDivergence, TraceFrame, TraceRecorder};
pub use types::{
    hash_canonical_str, joaat, quantize_mm_5, ActorSnapshot, ActorStateFlags, AnchorSnapshot,
    AnimClipHash, AnimDictHash, BonePoseOverride, EntityHandle, InternedId, LimbSlot,
    PoliceBoloSnapshot, RegionId, SceneInstanceId, SkeletonHash, SkeletonMetrics, SpatialClearance,
    SurfaceHit, TickId, TransformPod, VehicleSnapshot, WearableFlags, WitnessEvent, WorldSnapshot,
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
}
