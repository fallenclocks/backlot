//! Offline SceneRunner command and MockBridge state regression for a mid-loop abort.
use std::collections::BTreeMap;
use std::path::Path;

use backlot_bridge::{
    hash_canonical_str, joaat, EntityHandle, GameBridge, InternedId, MockBridge, SceneCommand,
    SkeletonMetrics, StampedCommand, TickId, TransformPod, WorldSnapshot, PRE_EXPR_IK_CLIP_HASH,
    PRE_EXPR_IK_MASK_HASH,
};
use backlot_stage::{
    load_packs_from_dir, ActorContextView, BclipFlags, BclipLibrary, CoreMeter, ManifestManager,
    RelMetric, ScenePhase, SceneRunner, WillingnessResult,
};
use glam::{Quat, Vec3};

#[derive(Debug)]
struct TestActorCtx(TickId);

impl ActorContextView for TestActorCtx {
    fn tick(&self) -> TickId {
        self.0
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

fn execute(bridge: &mut MockBridge, tick: TickId, commands: &mut Vec<SceneCommand>) {
    let stamped: Vec<_> = commands
        .drain(..)
        .map(|command| StampedCommand {
            issued_tick: tick,
            command,
        })
        .collect();
    bridge.execute_commands(tick, &stamped);
}

#[test]
fn abort_held_tonic_clears_grip_and_pose_before_same_actor_restart() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
    let loaded = load_packs_from_dir(&dir).unwrap();
    let pack = &loaded.packs[0];
    let mut clips = BclipLibrary::new();
    clips
        .load_dir_for_pack(
            &pack.pack.id,
            &dir,
            pack.assets.clips_dir.as_deref().unwrap_or("clips"),
        )
        .unwrap();

    let mut bridge = MockBridge::new(1.0 / 60.0);
    for spec in &pack.scenes[0].nodes[0].clips {
        let clip = clips
            .get_for_pack(Some(&pack.pack.id), spec.bclip_path.as_deref().unwrap())
            .unwrap();
        if clip.header.flags.contains(BclipFlags::TPOSE_REFERENCE) {
            bridge.register_tpose_clip(joaat(&spec.anim_clip) as u64);
        }
    }
    let skeleton = SkeletonMetrics::preset_average();
    let giver = bridge.spawn_actor(
        1,
        TransformPod::from_glam(Vec3::Y * 0.8, Quat::IDENTITY),
        skeleton,
        true,
    );
    let receiver = bridge.spawn_actor(
        2,
        TransformPod::from_glam(Vec3::ZERO, Quat::from_rotation_z(std::f32::consts::PI)),
        skeleton,
        false,
    );
    let roles = BTreeMap::from([("initiator".into(), giver), ("target".into(), receiver)]);
    let mut commands = Vec::new();
    let mut manager = ManifestManager::new(&loaded.packs, &mut commands);
    let mut runner = SceneRunner::new(1);
    let mut world = WorldSnapshot::with_capacity(4, 64, 2, 2);
    let scene_hash = hash_canonical_str("backlot.poc.tonic-care:tonic_care_feed");
    let bottle = hash_canonical_str("p_bottlemedicine01x");
    let grip = hash_canonical_str("__backlot_grasp_fingers");
    let body = hash_canonical_str("full_body_locomotion");
    let mut tick = 0;
    let mut previous = None;

    // Reuse the runner, bridge, manifest and both handles to expose leaked ownership.
    for _ in 0..2 {
        let id = runner
            .start_scene(&mut manager, scene_hash, roles.clone(), None, &mut commands)
            .unwrap();
        assert_ne!(previous, Some(id));
        assert!(runner.probe_grip_clearances(id).is_empty());
        previous = Some(id);
        execute(&mut bridge, tick, &mut commands);
        let mut attached = false;
        for _ in 0..240 {
            tick += 1;
            bridge.capture_snapshot(tick, &mut world);
            runner.tick_with_clips(
                &world,
                &mut manager,
                &TestActorCtx(tick),
                None,
                Some(&clips),
                &mut commands,
            );
            attached |= commands.iter().any(|cmd| {
                matches!(cmd,
                SceneCommand::AttachProp { actor, scene, prop_model_hash, .. }
                    if (*actor, *scene, *prop_model_hash) == (giver, id, bottle))
            });
            execute(&mut bridge, tick, &mut commands);
            if runner.node_elapsed_sec(id).is_some_and(|t| t >= 1.0) {
                break;
            }
        }
        assert!(matches!(runner.scene_phase(id), Some(ScenePhase::Playing)));
        assert!(runner.node_elapsed_sec(id).unwrap() >= 1.0);
        assert!(attached);
        assert_eq!(bridge.active_prop_count(), 1);
        let plans = runner.probe_grip_clearances(id);
        assert_eq!(plans.len(), 1);
        let (key, plan) = plans[0];
        assert_eq!(
            key,
            (
                giver,
                receiver,
                hash_canonical_str("tonic_vial_tip"),
                hash_canonical_str("mouth_entry")
            )
        );
        assert!(
            plan.last_hand_entry_clearance_m.is_finite() && plan.last_hand_entry_clearance_m > 0.0,
            "{plan:?}"
        );
        for (actor, mask) in [
            (giver, body),
            (receiver, body),
            (giver, grip),
            (giver, PRE_EXPR_IK_MASK_HASH),
        ] {
            let (_, weight, bones) = &bridge.actor_pose_override_layers(actor).unwrap()[&mask];
            assert!(
                *weight > 0.0
                    && bones
                        .iter()
                        .any(|bone| bone.weight > 0.0 && bone.local_rotation.is_some())
            );
        }

        assert!(runner.abort_scene(&mut manager, id, &mut commands));
        assert!(commands.iter().any(|cmd| matches!(cmd,
            SceneCommand::DetachProp { actor, scene, prop_model_hash }
                if (*actor, *scene, *prop_model_hash) == (giver, id, bottle))));
        for (clip, mask) in [
            (hash_canonical_str("__backlot_grasp_fingers:clip"), grip),
            (PRE_EXPR_IK_CLIP_HASH, PRE_EXPR_IK_MASK_HASH),
        ] {
            assert!(commands.iter().any(|cmd| matches!(cmd,
                SceneCommand::ApplyBonePoseOverrides { actor, clip_hash, bone_mask, weight, overrides, .. }
                    if (*actor, *clip_hash, *bone_mask) == (giver, clip, mask)
                        && *weight == 0.0 && overrides.is_empty())));
        }
        execute(&mut bridge, tick, &mut commands);
        assert_eq!(runner.active_count(), 0);
        assert_eq!(runner.active_fading_release_count(), 0);

        // Immediate cleanup must survive the first resumed simulation tick.
        for resumed in [false, true] {
            if resumed {
                tick += 1;
                bridge.capture_snapshot(tick, &mut world);
                runner.tick_with_clips(
                    &world,
                    &mut manager,
                    &TestActorCtx(tick),
                    None,
                    Some(&clips),
                    &mut commands,
                );
                execute(&mut bridge, tick, &mut commands);
            }
            assert!(runner.probe_grip_clearances(id).is_empty());
            for actor in [giver, receiver] {
                assert!(bridge.actor_pose_override_layers(actor).unwrap().is_empty());
                assert!(bridge.actor_six_dof_effectors(actor).unwrap().is_empty());
            }
            assert_eq!(bridge.active_prop_count(), 0);
            assert_eq!(bridge.ai_locked_count(), 0);
            assert_eq!(bridge.active_collision_suppressions(), 0);
            assert_eq!(bridge.unclosed_appearance_snapshots(), 0);
            assert_eq!(manager.ledger.active_dict_count(), 0);
        }
    }
}
