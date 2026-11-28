//! Off-thread 1Hz ambient NPC simulation, bounded LRU `ActorProfile` registry,
//! extensible `CustomMeter`/`StatusTag` channels, and atomic versioned JSON sidecar persistence.

pub mod persistence;
pub mod profile;
pub mod sim;

pub use persistence::{
    compute_payload_checksum, load_sidecar, save_sidecar_atomic, PersistenceError, SidecarEnvelope,
    SidecarPayload, SIDECAR_MAGIC, SIDECAR_SCHEMA_VERSION,
};
pub use profile::{
    ActorProfile, CustomMeterState, PersonalityTraits, ProfileRegistry, RelationshipMemory,
};
pub use sim::{ActorSim, CastReadView, LodRing, SimProposal};

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        hash_canonical_str, ActorSnapshot, ActorStateFlags, EntityHandle, SkeletonMetrics,
        TransformPod, WitnessEvent, WorldSnapshot,
    };
    use backlot_stage::{ActorContextView, CoreMeter, RelMetric};

    use super::*;

    fn make_actor(raw: u32, seed: u64, flags: ActorStateFlags) -> ActorSnapshot {
        ActorSnapshot {
            handle: EntityHandle::new(raw, 1),
            actor_seed: seed,
            archetype_hash: 1,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            bone_slice: (0, 0),
            flags,
            health_norm: 1.0,
            stamina_norm: 0.9,
            active_anchor_id: None,
        }
    }

    #[test]
    fn custom_meters_decay_tags_expire_and_willingness_reflects_grudge() {
        let mut sim = ActorSim::new(16);
        let a = EntityHandle::new(1, 1);
        let b = EntityHandle::new(2, 1);

        let mut world = WorldSnapshot {
            tick: 1,
            sim_time_sec: 1.0,
            ..Default::default()
        };
        world.actors.push(make_actor(1, 1001, ActorStateFlags::IS_PLAYER));
        world.actors.push(make_actor(2, 2002, ActorStateFlags::empty()));

        let mut cmds = Vec::new();
        sim.tick_1hz(&world, &[], None, &mut cmds);

        let meter_id = sim.set_custom_meter(
            2002,
            "needs:hydration",
            CustomMeterState {
                value: 0.8,
                decay_per_sec: 0.1,
                min: 0.0,
                max: 1.0,
            },
        );
        let tag_id = sim.add_status_tag(2002, "status:tired", Some(2.5));

        assert!((sim.core_meter(b, CoreMeter::Stamina).unwrap() - 0.9).abs() < 1e-5);
        assert!((sim.custom_meter(b, meter_id).unwrap() - 0.8).abs() < 1e-5);
        assert!(sim.has_status_tag(b, tag_id));

        // Advance 2 seconds: meter decays by 0.2, timed tag expires (3.0 >= 2.5).
        world.tick = 121;
        world.sim_time_sec = 3.0;
        sim.tick_1hz(&world, &[], None, &mut cmds);
        assert!((sim.custom_meter(b, meter_id).unwrap() - 0.6).abs() < 1e-4);
        assert!(!sim.has_status_tag(b, tag_id));

        // High grudge causes willingness rejection.
        sim.record_outcome(b, a, 0.2, -0.5, 0.9);
        assert!(sim.relationship(b, a, RelMetric::Grudge) >= 0.85);
        let w = sim.evaluate_willingness(b, &[a], &[]);
        assert!(!w.accepted);
    }

    #[test]
    fn lru_eviction_and_atomic_sidecar_checksum_roundtrip() {
        let mut reg = ProfileRegistry::new(2);
        reg.get_or_create_mut(10, 1);
        reg.get_or_create_mut(20, 2);
        reg.get_or_create_mut(30, 3); // Evicts seed 10 (oldest tick)
        assert_eq!(reg.len(), 2);
        assert!(reg.get(10).is_none());
        assert!(reg.get(20).is_some());
        assert!(reg.get(30).is_some());

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let path = dir.join(format!("backlot_test_slot_{pid}.simstate"));
        let bad_path = dir.join(format!("backlot_test_bad_{pid}.simstate"));
        let bak_path = dir.join(format!("backlot_test_slot_{pid}.simstate.bak"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bad_path);
        let _ = std::fs::remove_file(&bak_path);

        let saved = save_sidecar_atomic(&path, 0xDEAD_BEEF, 42.0, &reg).unwrap();
        let loaded = load_sidecar(&path).unwrap();
        assert_eq!(saved, loaded);

        // Corrupt checksum and confirm detection.
        let mut corrupted = std::fs::read_to_string(&path).unwrap();
        corrupted = corrupted.replace(&saved.checksum.to_string(), "12345");
        std::fs::write(&bad_path, corrupted).unwrap();
        assert!(matches!(
            load_sidecar(&bad_path),
            Err(PersistenceError::ChecksumMismatch { .. })
        ));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bad_path);
        let _ = std::fs::remove_file(&bak_path);
    }

    #[test]
    fn cast_hardening_first_tick_dt_inverted_meters_witness_filter_and_despawn_abort() {
        let mut sim = ActorSim::new(16);
        let a = EntityHandle::new(1, 1);
        let b = EntityHandle::new(2, 1);
        let bystander = EntityHandle::new(3, 1);

        // Inverted meter bounds must sanitize instead of panicking in tick_1hz.
        let inv_id = sim.set_custom_meter(
            2002,
            "needs:inverted",
            CustomMeterState {
                value: 0.8,
                decay_per_sec: 0.1,
                min: 2.0,
                max: 1.0,
            },
        );
        // Pre-expired tag when sim_time_sec starts at 100.0.
        let expired_tag = sim.add_status_tag(2002, "status:old", Some(50.0));

        let mut world = WorldSnapshot {
            tick: 1,
            sim_time_sec: 100.0,
            ..Default::default()
        };
        world.actors.push(make_actor(1, 1001, ActorStateFlags::IS_PLAYER));
        world.actors.push(make_actor(2, 2002, ActorStateFlags::empty()));
        world.actors.push(make_actor(3, 3003, ActorStateFlags::empty()));
        // Witness for non-scene actor must be ignored; witness for active scene actor fires once (cooldown).
        world.witnesses.push(WitnessEvent {
            witness: a, // IS_PLAYER witness ignored
            subject: b,
            distance_m: 5.0,
            line_of_sight: true,
        });
        world.witnesses.push(WitnessEvent {
            witness: bystander,
            subject: b,
            distance_m: 8.0,
            line_of_sight: true,
        });

        let mut cmds = Vec::new();
        let tag = hash_canonical_str("public_disturbance");
        let p1 = sim.tick_1hz(&world, &[b], Some(tag), &mut cmds);
        // First tick dt_sec must be 0.0 -> custom meter value not wiped by jump from 0 -> 100s.
        assert!((sim.custom_meter(b, inv_id).unwrap() - 1.0).abs() < 1e-5);
        assert!(!sim.has_status_tag(b, expired_tag));
        assert_eq!(cmds.len(), 1);
        assert_eq!(
            p1.iter()
                .filter(|p| matches!(p, SimProposal::WitnessReported { .. }))
                .count(),
            1
        );

        // Second tick 1s later: witness alert is still on 10s cooldown -> 0 new alerts.
        world.tick = 61;
        world.sim_time_sec = 101.0;
        cmds.clear();
        let p2 = sim.tick_1hz(&world, &[b], Some(tag), &mut cmds);
        assert!(cmds.is_empty());
        assert!(p2.is_empty());

        // Despawn active scene actor `b` -> EmergencyAbortActor("actor_despawned").
        world.actors.retain(|act| act.handle != b);
        world.tick = 121;
        world.sim_time_sec = 102.0;
        let p3 = sim.tick_1hz(&world, &[b], Some(tag), &mut cmds);
        assert!(p3.iter().any(|p| matches!(
            p,
            SimProposal::EmergencyAbortActor { actor, reason } if *actor == b && reason == "actor_despawned"
        )));
    }

    #[test]
    fn witness_alert_and_combat_emergency_abort() {
        let mut sim = ActorSim::new(16);
        let a = EntityHandle::new(1, 1);
        let witness = EntityHandle::new(3, 1);

        let mut world = WorldSnapshot {
            tick: 60,
            sim_time_sec: 1.0,
            ..Default::default()
        };
        world.actors.push(make_actor(1, 1001, ActorStateFlags::IN_COMBAT));
        world.actors.push(make_actor(3, 3003, ActorStateFlags::empty()));
        world.witnesses.push(WitnessEvent {
            witness,
            subject: a,
            distance_m: 12.0,
            line_of_sight: true,
        });

        let mut cmds = Vec::new();
        let tag = hash_canonical_str("combat_assault");
        let proposals = sim.tick_1hz(&world, &[a], Some(tag), &mut cmds);

        assert!(proposals
            .iter()
            .any(|p| matches!(p, SimProposal::EmergencyAbortActor { actor, .. } if *actor == a)));
        assert!(proposals
            .iter()
            .any(|p| matches!(p, SimProposal::WitnessReported { witness: w, .. } if *w == witness)));
        assert_eq!(cmds.len(), 1);
    }
}
