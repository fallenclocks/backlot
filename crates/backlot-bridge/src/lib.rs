//! Engine-agnostic bridge contracts, zero-allocation triple-buffered `WorldSnapshot`,
//! dual-channel wait-free SPSC `CommandQueue`, deterministic trace recorder, and `MockBridge`.

pub mod bridge;
pub mod command_queue;
pub mod fs_util;
#[cfg(feature = "mock")]
pub mod mock;
pub mod paths;
pub mod snapshot_buffer;
pub mod trace;
pub mod types;

pub use bridge::{AnimDictStatus, BridgeCapabilities, GameBridge};
pub use command_queue::{
    command_queue_pair, CommandChannel, CommandConsumer, CommandProducer, CommandQueueError,
    QueueTelemetrySnapshot, SceneCommand, StampedCommand,
};
pub use fs_util::{backup_path_for, write_file_atomic, write_file_atomic_with_backup};
#[cfg(feature = "mock")]
pub use mock::MockBridge;
pub use paths::BacklotPaths;
pub use snapshot_buffer::{triple_buffered_snapshot, SnapshotReader, SnapshotWriter};
pub use trace::{diff_traces, TraceDivergence, TraceFrame, TraceRecorder};
pub use types::{
    hash_canonical_str, joaat, quantize_mm_5, ActorSnapshot, ActorStateFlags, AnchorSnapshot,
    AnimClipHash, AnimDictHash, EntityHandle, InternedId, LimbSlot, SceneInstanceId, SkeletonHash,
    SkeletonMetrics, SpatialClearance, SurfaceHit, TickId, TransformPod, WitnessEvent,
    WorldSnapshot,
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
}
