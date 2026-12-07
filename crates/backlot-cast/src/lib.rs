//! Off-thread 1Hz ambient NPC simulation, bounded LRU `ActorProfile` registry,
//! extensible `CustomMeter`/`StatusTag` channels, and atomic versioned JSON sidecar persistence.

pub mod chronicle;
pub mod persistence;
pub mod profile;
pub mod quest;
pub mod schedule;
pub mod sim;

pub use chronicle::{
    compute_chronicle_checksum, load_chronicle, save_chronicle_atomic, ChronicleEnvelope,
    ChronicleError, RegionReputation, RumorEvent, WorldChronicle, CHRONICLE_MAGIC,
    CHRONICLE_SCHEMA_VERSION, MAX_CHRONICLE_BYTES, MAX_CHRONICLE_ENTRIES,
};

pub use persistence::{
    compute_envelope_checksum, compute_payload_checksum, load_sidecar, load_sidecar_with_backup,
    save_sidecar_atomic, save_sidecar_atomic_full, save_sidecar_atomic_with_plugin_data,
    PersistenceError, SidecarEnvelope, SidecarPayload, MAX_PLUGIN_COSAVE_KEYS,
    MAX_PLUGIN_COSAVE_PLUGINS, MAX_PLUGIN_COSAVE_VAL_BYTES, MAX_SIDECAR_BYTES,
    MAX_SIDECAR_PROFILES, MAX_SIDECAR_QUESTS, MAX_SIDECAR_SCHEDULES, SIDECAR_MAGIC,
    SIDECAR_SCHEMA_VERSION,
};
pub use profile::{
    ActorProfile, ActorSignature, ActorTier, CustomMeterState, GameClockTimer, PersonalityTraits,
    ProfileRegistry, RelationshipMemory,
};
pub use quest::{
    DynamicAliasBinding, DynamicAliasSpec, DynamicAliasStrategy, QuestActionSpec, QuestEventInput,
    QuestGraphRuntime, QuestObjectiveSpec, QuestRuntimeState, QuestSpec, QuestStageSpec,
    QuestTickOutput, QuestTransitionSpec, QuestTriggerKind,
};
pub use schedule::{ActorScheduleSpec, AiPackageKind, ScheduleEvaluator, ScheduleWindow};
pub use sim::{ActorSim, CastReadView, LodRing, SimProposal};

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        hash_canonical_str, ActorSnapshot, ActorStateFlags, EntityHandle, SceneCommand,
        SkeletonMetrics, TransformPod, WitnessEvent, WorldSnapshot,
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
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags,
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 0.9,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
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

    #[test]
    fn sidecar_metadata_tampering_triggers_checksum_mismatch() {
        let mut reg = ProfileRegistry::new(4);
        reg.get_or_create_mut(42, 1);

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let path = dir.join(format!("backlot_meta_tamper_{pid}.simstate"));
        let slot_tamper = dir.join(format!("backlot_meta_tamper_slot_{pid}.simstate"));
        let time_tamper = dir.join(format!("backlot_meta_tamper_time_{pid}.simstate"));
        let bak_path = dir.join(format!("backlot_meta_tamper_{pid}.simstate.bak"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&slot_tamper);
        let _ = std::fs::remove_file(&time_tamper);
        let _ = std::fs::remove_file(&bak_path);

        let saved = save_sidecar_atomic(&path, 0x1111_2222_3333_4444, 123.5, &reg).unwrap();
        let mut raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();

        // Tamper with save_slot_hash while leaving checksum and payload untouched.
        raw["save_slot_hash"] = serde_json::json!(0x9999_8888_7777_6666u64);
        std::fs::write(&slot_tamper, serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(matches!(
            load_sidecar(&slot_tamper),
            Err(PersistenceError::ChecksumMismatch { .. })
        ));

        // Restore save_slot_hash and tamper with saved_at_sim_sec.
        raw["save_slot_hash"] = serde_json::json!(saved.save_slot_hash);
        raw["saved_at_sim_sec"] = serde_json::json!(999.25f64);
        std::fs::write(&time_tamper, serde_json::to_vec(&raw).unwrap()).unwrap();
        assert!(matches!(
            load_sidecar(&time_tamper),
            Err(PersistenceError::ChecksumMismatch { .. })
        ));

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&slot_tamper);
        let _ = std::fs::remove_file(&time_tamper);
        let _ = std::fs::remove_file(&bak_path);
    }

    #[test]
    fn load_sidecar_with_backup_recovers_from_corrupted_primary() {
        let mut reg1 = ProfileRegistry::new(4);
        reg1.get_or_create_mut(101, 1);

        let mut reg2 = ProfileRegistry::new(4);
        reg2.get_or_create_mut(202, 2);

        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let path = dir.join(format!("backlot_backup_recover_{pid}.simstate"));
        let bak_path = dir.join(format!("backlot_backup_recover_{pid}.simstate.bak"));
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bak_path);

        // First save creates primary; second save rotates first into `.bak`.
        let first = save_sidecar_atomic(&path, 0xAAAA, 10.0, &reg1).unwrap();
        let second = save_sidecar_atomic(&path, 0xBBBB, 20.0, &reg2).unwrap();

        let (ok_env, used_bak) = load_sidecar_with_backup(&path).unwrap();
        assert!(!used_bak);
        assert_eq!(ok_env, second);

        // Corrupt primary file; backup recovery should load `first`.
        std::fs::write(&path, b"{corrupted json").unwrap();
        let (recovered, used_bak) = load_sidecar_with_backup(&path).unwrap();
        assert!(used_bak);
        assert_eq!(recovered, first);

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&bak_path);
    }

    #[test]
    fn rolling_cosave_backups_rotate_and_recover_from_older_generation() {
        let mut envs = Vec::new();
        let dir = std::env::temp_dir().join(format!("backlot_rolling_cosave_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slot.simstate");

        for i in 1..=6u64 {
            let mut reg = ProfileRegistry::new(4);
            reg.get_or_create_mut(i, i);
            let env = save_sidecar_atomic(&path, 0x1000 + i, i as f64 * 10.0, &reg).unwrap();
            envs.push(env);
        }

        // Generations 1..=5 should hold saves #5, #4, #3, #2, #1 respectively.
        let bak1 = backlot_bridge::backup_generation_path_for(&path, 1);
        let bak3 = backlot_bridge::backup_generation_path_for(&path, 3);
        let bak5 = backlot_bridge::backup_generation_path_for(&path, 5);
        assert!(bak1.is_file() && bak3.is_file() && bak5.is_file());

        // Corrupt primary, .bak, and .bak.2 so recovery must skip forward to .bak.3 (save #3).
        std::fs::write(&path, b"bad").unwrap();
        std::fs::write(&bak1, b"also bad").unwrap();
        std::fs::write(backlot_bridge::backup_generation_path_for(&path, 2), b"also bad").unwrap();

        let (recovered, used_bak) = load_sidecar_with_backup(&path).unwrap();
        assert!(used_bak);
        assert_eq!(recovered, envs[2]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_witness_handle_does_not_trigger_alert() {
        let mut sim = ActorSim::new(16);
        let subject = EntityHandle::new(1, 1);
        let ghost_witness = EntityHandle::new(99, 1);

        let mut world = WorldSnapshot {
            tick: 60,
            sim_time_sec: 1.0,
            ..Default::default()
        };
        world
            .actors
            .push(make_actor(1, 1001, ActorStateFlags::empty()));
        // Note: `ghost_witness` is NOT in `world.actors`.
        world.witnesses.push(WitnessEvent {
            witness: ghost_witness,
            subject,
            distance_m: 5.0,
            line_of_sight: true,
        });

        let mut cmds = Vec::new();
        let tag = hash_canonical_str("public_disturbance");
        let proposals = sim.tick_1hz(&world, &[subject], Some(tag), &mut cmds);
        assert!(cmds.is_empty());
        assert!(proposals.is_empty());
    }

    #[test]
    fn tick_1hz_with_actor_tags_prevents_cross_scene_tag_bleed() {
        let mut sim = ActorSim::new(16);
        let actor_a = EntityHandle::new(1, 1);
        let actor_b = EntityHandle::new(2, 1);
        let bystander = EntityHandle::new(3, 1);

        let mut world = WorldSnapshot {
            tick: 60,
            sim_time_sec: 5.0,
            ..Default::default()
        };
        world
            .actors
            .push(make_actor(1, 1001, ActorStateFlags::empty()));
        world
            .actors
            .push(make_actor(2, 2002, ActorStateFlags::empty()));
        world
            .actors
            .push(make_actor(3, 3003, ActorStateFlags::empty()));

        // Bystander sees BOTH actor_a (flagged scene) and actor_b (unflagged private scene).
        world.witnesses.push(WitnessEvent {
            witness: bystander,
            subject: actor_a,
            distance_m: 6.0,
            line_of_sight: true,
        });
        world.witnesses.push(WitnessEvent {
            witness: bystander,
            subject: actor_b,
            distance_m: 6.0,
            line_of_sight: true,
        });

        let tag_a = hash_canonical_str("scene_a_public");
        let mut cmds = Vec::new();
        let proposals = sim.tick_1hz_with_actor_tags(
            &world,
            &[(actor_a, Some(tag_a)), (actor_b, None)],
            &mut cmds,
        );

        assert_eq!(cmds.len(), 1);
        assert!(matches!(
            cmds[0],
            backlot_bridge::SceneCommand::TriggerNativeWitnessAlert {
                witness,
                subject,
                tag
            } if witness == bystander && subject == actor_a && tag == tag_a
        ));
        assert_eq!(proposals.len(), 1);
        assert!(matches!(
            proposals[0],
            SimProposal::WitnessReported {
                witness,
                subject,
                tag
            } if witness == bystander && subject == actor_a && tag == tag_a
        ));
    }

    #[test]
    fn load_from_sidecar_clears_stale_handle_to_seed_mappings() {
        let mut sim = ActorSim::new(16);
        let stale_handle = EntityHandle::new(7, 1);

        let mut world = WorldSnapshot {
            tick: 10,
            sim_time_sec: 1.0,
            ..Default::default()
        };
        world
            .actors
            .push(make_actor(7, 7007, ActorStateFlags::empty()));
        let mut cmds = Vec::new();
        sim.tick_1hz(&world, &[], None, &mut cmds);
        assert!(sim.core_meter(stale_handle, CoreMeter::Stamina).is_some());

        // Build a sidecar directly with out-of-range values to verify clamping in `load_from_sidecar`.
        let mut prof = ActorProfile::new(7007, 1);
        prof.stamina = 2.5; // out-of-range value should clamp on load
        prof.relationships.insert(
            9009,
            RelationshipMemory {
                familiarity: 3.0,
                trust: -4.0,
                grudge: 2.0,
            },
        );
        let payload = SidecarPayload {
            profiles: vec![prof],
            plugin_data: Default::default(),
            quests: Default::default(),
            active_schedules: Default::default(),
        };
        let env = SidecarEnvelope {
            magic: SIDECAR_MAGIC.to_string(),
            schema_version: SIDECAR_SCHEMA_VERSION,
            save_slot_hash: 1,
            saved_at_sim_sec: 50.0,
            checksum: compute_envelope_checksum(SIDECAR_SCHEMA_VERSION, 1, 50.0, &payload).unwrap(),
            payload,
        };

        sim.load_from_sidecar(&env, 20);
        assert!(sim.core_meter(stale_handle, CoreMeter::Stamina).is_none());
        let view = sim.snapshot_read_view();
        assert!(view.core_meter(stale_handle, CoreMeter::Stamina).is_none());
        let loaded_prof = sim.registry.get(7007).unwrap();
        assert!((loaded_prof.stamina - 1.0).abs() < 1e-6);
        let rel = loaded_prof.relationships.get(&9009).unwrap();
        assert!((rel.familiarity - 1.0).abs() < 1e-6);
        assert!((rel.trust - (-1.0)).abs() < 1e-6);
        assert!((rel.grudge - 1.0).abs() < 1e-6);
    }

    #[test]
    fn oversized_sidecar_and_excess_profiles_are_rejected() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let oversized_path = dir.join(format!("backlot_oversized_{pid}.simstate"));
        let too_many_path = dir.join(format!("backlot_too_many_{pid}.simstate"));
        let _ = std::fs::remove_file(&oversized_path);
        let _ = std::fs::remove_file(&too_many_path);

        // 1. Oversized file (> MAX_SIDECAR_BYTES) is rejected without loading into memory.
        {
            let file = std::fs::File::create(&oversized_path).unwrap();
            file.set_len((MAX_SIDECAR_BYTES as u64) + 1).unwrap();
        }
        assert!(matches!(
            load_sidecar(&oversized_path),
            Err(PersistenceError::InvalidData(_))
        ));

        // 2. Sidecar with MAX_SIDECAR_PROFILES + 1 profiles is rejected.
        let profiles: Vec<ActorProfile> = (0..=(MAX_SIDECAR_PROFILES as u64))
            .map(|seed| ActorProfile::new(seed, 0))
            .collect();
        let payload = SidecarPayload {
            profiles,
            plugin_data: Default::default(),
            quests: Default::default(),
            active_schedules: Default::default(),
        };
        let checksum =
            compute_envelope_checksum(SIDECAR_SCHEMA_VERSION, 7, 1.0, &payload).unwrap();
        let env = SidecarEnvelope {
            magic: SIDECAR_MAGIC.to_string(),
            schema_version: SIDECAR_SCHEMA_VERSION,
            save_slot_hash: 7,
            saved_at_sim_sec: 1.0,
            checksum,
            payload,
        };
        std::fs::write(&too_many_path, serde_json::to_vec(&env).unwrap()).unwrap();
        assert!(matches!(
            load_sidecar(&too_many_path),
            Err(PersistenceError::InvalidData(_))
        ));

        let _ = std::fs::remove_file(&oversized_path);
        let _ = std::fs::remove_file(&too_many_path);
    }

    #[test]
    fn key_intern_table_prunes_unused_keys_after_eviction() {
        let mut reg = ProfileRegistry::new(2);
        for i in 0..2100u64 {
            let key = format!("custom:meter_{i}");
            let prof = reg.get_or_create_mut(i, i);
            prof.custom_meters.insert(
                key.clone(),
                CustomMeterState {
                    value: 0.5,
                    decay_per_sec: 0.0,
                    min: 0.0,
                    max: 1.0,
                },
            );
            reg.register_key(&key);
        }
        // Post-eviction threshold pruning should have fired once > 2048 keys accumulated,
        // keeping the intern table bounded well below 2100.
        assert_eq!(reg.len(), 2);
        assert!(reg.interned_key_count() < 100);
        reg.prune_unused_keys();
        assert!(reg.interned_key_count() <= 2);
    }

    #[test]
    fn world_chronicle_tracks_masked_anonymity_propagation_and_checksummed_persistence() {
        let mut sim = ActorSim::new(16);
        let r_downtown = sim.chronicle.register_region("downtown", &["harbor"]);
        let r_harbor = sim.chronicle.register_region("harbor", &["downtown"]);

        // Masked subject raises regional heat anonymously without storing subject_seed.
        let masked_subj = EntityHandle::new(10, 1);
        let witness = EntityHandle::new(11, 1);
        let mut world = WorldSnapshot {
            tick: 60,
            sim_time_sec: 10.0,
            ..Default::default()
        };
        world.actors.push(make_actor(
            10,
            7777,
            ActorStateFlags::IS_PLAYER | ActorStateFlags::MASKED,
        ));
        world.actors.push(make_actor(11, 8888, ActorStateFlags::empty()));
        world.witnesses.push(WitnessEvent {
            witness,
            subject: masked_subj,
            distance_m: 6.0,
            line_of_sight: true,
        });
        let mut cmds = Vec::new();
        let tag = hash_canonical_str("disturbance");
        sim.tick_1hz(&world, &[masked_subj], Some(tag), &mut cmds);
        assert_eq!(sim.chronicle.rumors().len(), 1);
        assert!(sim.chronicle.rumors()[0].anonymous_masked);
        assert_eq!(sim.chronicle.rumors()[0].subject_seed, None);

        // High-severity downtown rumor propagates to harbor neighbor.
        sim.chronicle
            .record_witnessed_event("downtown", 9999, false, "brawl", 0.80, 12.0, 60.0);
        sim.chronicle.propagate_and_decay(13.0, 1.0);
        assert!(sim.chronicle.region_reputation(r_downtown).unwrap().heat > 0.0);
        assert!(sim
            .chronicle
            .rumors()
            .iter()
            .any(|r| r.region_id == r_harbor && r.tag == "brawl" && r.spread_hops == 1));

        // Expired rumors prune cleanly.
        sim.chronicle.propagate_and_decay(500.0, 1.0);
        assert!(sim.chronicle.rumors().is_empty());

        // Atomic JSON save/load & tamper check.
        let dir = std::env::temp_dir().join(format!(
            "backlot_chronicle_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("world_chronicle.json");
        save_chronicle_atomic(&path, &sim.chronicle).unwrap();
        let loaded = load_chronicle(&path).unwrap();
        assert_eq!(loaded.chronicle, sim.chronicle);

        let mut tampered = std::fs::read_to_string(&path).unwrap();
        tampered = tampered.replace(&loaded.checksum.to_string(), "123");
        std::fs::write(&path, tampered).unwrap();
        assert!(matches!(
            load_chronicle(&path),
            Err(ChronicleError::ChecksumMismatch { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn plugin_cosave_data_and_venue_region_witness_roundtrip() {
        let mut sim = ActorSim::default();
        assert!(sim.set_plugin_data("mod.ostim", "last_stage", "climax".to_string()));
        assert_eq!(sim.get_plugin_data("mod.ostim", "last_stage"), Some("climax"));

        let mut world = WorldSnapshot::with_capacity(4, 32, 1, 1);
        world.tick = 1;
        world.sim_time_sec = 5.0;
        world.venue_tag = 0xCAFE_BABE;
        let witness = EntityHandle::new(10, 1);
        let subject = EntityHandle::new(11, 1);
        world.actors.push(ActorSnapshot {
            handle: witness,
            actor_seed: 1001,
            archetype_hash: 0,
            flags: ActorStateFlags::empty(),
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            active_anchor_id: None,
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
        });
        world.actors.push(ActorSnapshot {
            handle: subject,
            actor_seed: 2002,
            archetype_hash: 0,
            flags: ActorStateFlags::empty(),
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            active_anchor_id: None,
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
        });
        world.witnesses.push(WitnessEvent {
            witness,
            subject,
            distance_m: 3.0,
            line_of_sight: true,
        });
        let mut cmds = Vec::new();
        let _ = sim.tick_1hz_with_actor_tags(
            &world,
            &[(subject, Some(hash_canonical_str("public_disturbance")))],
            &mut cmds,
        );
        let expected_region = hash_canonical_str("region:00000000cafebabe");
        assert!(sim.chronicle.region_reputation(expected_region).is_some());

        let dir = std::env::temp_dir().join(format!(
            "backlot_plugin_cosave_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("slot.simstate");
        save_sidecar_atomic_with_plugin_data(&path, 42, 5.0, &sim.registry, &sim.plugin_data)
            .unwrap();
        let (env, _) = load_sidecar_with_backup(&path).unwrap();
        let mut sim2 = ActorSim::default();
        sim2.load_from_sidecar(&env, 2);
        assert_eq!(sim2.get_plugin_data("mod.ostim", "last_stage"), Some("climax"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vip_actor_pinning_survives_lru_and_game_clock_timers_fire_across_skips() {
        let mut sim = ActorSim::new(2);
        sim.promote_actor(
            101,
            ActorTier::Vip,
            Some(ActorSignature {
                archetype_hash: 0xAA,
                skeleton_hash: 0,
                outfit_hash: 0xBB,
                wearables_bits: 3,
                alias: Some("LuciaContact".into()),
            }),
        );
        // Fill past capacity=2 with Ephemeral and Promoted actors; VIP 101 must survive LRU!
        sim.registry.get_or_create_ephemeral_mut(202, 1);
        sim.registry.get_or_create_mut(303, 2);
        sim.registry.get_or_create_mut(404, 3);
        assert!(sim.registry.get(101).is_some(), "VIP actor must be exempt from LRU eviction");
        assert_eq!(sim.registry.get(101).unwrap().tier, ActorTier::Vip);

        // Schedule a repeating game-clock timer on VIP 101.
        let mut world = WorldSnapshot::with_capacity(4, 4, 2, 2);
        world.tick = 1;
        world.game_clock_sec = 1000.0;
        world.actors.push(ActorSnapshot {
            handle: EntityHandle::new(1, 1),
            actor_seed: 101,
            archetype_hash: 0xAA,
            flags: ActorStateFlags::empty(),
            wearables: backlot_bridge::WearableFlags::empty(),
            outfit_hash: 0xBB,
            health_norm: 1.0,
            stamina_norm: 1.0,
            root: TransformPod::IDENTITY,
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: SkeletonMetrics::preset_average(),
            active_anchor_id: None,
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: Default::default(),
        });
        let mut cmds = Vec::new();
        let _ = sim.tick_1hz_with_actor_tags(&world, &[], &mut cmds);
        assert!(sim.set_game_timer(101, "rent_due", 3600.0, Some(3600.0)));

        // Save sidecar -> Ephemeral 202 excluded, VIP 101 & game_timers persisted.
        let dir = std::env::temp_dir().join(format!("backlot_vip_timer_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vip.simstate");
        save_sidecar_atomic_with_plugin_data(&path, 1, 10.0, &sim.registry, &sim.plugin_data).unwrap();
        let (env, _) = load_sidecar_with_backup(&path).unwrap();
        assert!(env.payload.profiles.iter().any(|p| p.actor_seed == 101 && p.tier == ActorTier::Vip));
        assert!(!env.payload.profiles.iter().any(|p| p.actor_seed == 202));

        // Time-skip 4000 game seconds -> GameTimerFired proposal emitted and rescheduled for repeat.
        world.tick = 2;
        world.game_clock_sec = 5000.0;
        let props = sim.tick_1hz_with_actor_tags(&world, &[], &mut cmds);
        assert!(props.iter().any(|p| matches!(
            p,
            SimProposal::GameTimerFired { actor_seed: 101, timer_key } if timer_key == "rent_due"
        )));
        let timer = sim
            .registry
            .get(101)
            .unwrap()
            .game_timers
            .get("rent_due")
            .unwrap();
        assert!(timer.expires_at_game_sec > 5000.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_gtasim1_sidecar_omitting_quests_and_base_sig_validates_exact_checksum() {
        let legacy_payload_raw = r#"{"profiles":[{"actor_seed":42,"personality":{"boldness":0.5,"sociability":0.6,"volatility":0.2},"tier":"promoted","stamina":1.0,"comfort":0.5,"stress":0.0,"engagement":0.5,"custom_meters":{},"status_tags":{},"relationships":{}}]}"#;
        let legacy_bytes = legacy_payload_raw.as_bytes();
        let mut h: u32 = 0x811c9dc5;
        for bytes in [
            &SIDECAR_SCHEMA_VERSION.to_le_bytes()[..],
            &77u64.to_le_bytes()[..],
            &12.5f64.to_bits().to_le_bytes()[..],
            legacy_bytes,
        ] {
            for &b in bytes {
                h ^= b as u32;
                h = h.wrapping_mul(0x01000193);
            }
        }
        let legacy_env_json = format!(
            r#"{{"magic":"{SIDECAR_MAGIC}","schema_version":{SIDECAR_SCHEMA_VERSION},"save_slot_hash":77,"saved_at_sim_sec":12.5,"checksum":{h},"payload":{legacy_payload_raw}}}"#
        );
        let dir =
            std::env::temp_dir().join(format!("backlot_legacy_sidecar_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("legacy.simstate");
        std::fs::write(&p, legacy_env_json).unwrap();

        let loaded = load_sidecar(&p).expect("legacy v1 GTASIM1 checksum must still pass");
        assert_eq!(loaded.payload.profiles.len(), 1);
        assert!(loaded.payload.quests.is_empty());
        assert!(loaded.payload.active_schedules.is_empty());

        // Also confirm saving empty quests/schedules omits those keys identically.
        let p2 = dir.join("empty_new.simstate");
        let saved = save_sidecar_atomic(&p2, 77, 12.5, &ProfileRegistry::default()).unwrap();
        let saved_val = serde_json::to_value(&saved.payload).unwrap();
        assert!(saved_val.get("quests").is_none());
        assert!(saved_val.get("active_schedules").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quest_graph_transitions_and_dynamic_alias_rebinds_across_despawn_and_outfit_change() {
        let mut sim = ActorSim::new(16);
        sim.promote_actor(
            707,
            ActorTier::Vip,
            Some(ActorSignature {
                archetype_hash: 0xDEAD_BEEF,
                skeleton_hash: 0x1111,
                outfit_hash: 0x2222,
                wearables_bits: 0,
                alias: Some("Contact".into()),
            }),
        );
        // Simulate outfit swap preserving `base_signature`.
        if let Some(p) = sim.registry.get_mut(707, 1) {
            p.signature = Some(ActorSignature {
                archetype_hash: 0xDEAD_BEEF,
                skeleton_hash: 0x1111,
                outfit_hash: 0x9999,
                wearables_bits: 1,
                alias: Some("Contact".into()),
            });
        }

        let mut quests = QuestGraphRuntime::new();
        quests.register_quest(QuestSpec {
            id: "heist_intro".into(),
            title: "Beach Rendezvous".into(),
            initial_stage: "meet".into(),
            aliases: vec![DynamicAliasSpec {
                id: "vip_contact".into(),
                strategy: DynamicAliasStrategy::BySignature {
                    signature: ActorSignature {
                        archetype_hash: 0xDEAD_BEEF,
                        skeleton_hash: 0x1111,
                        outfit_hash: 0x2222,
                        wearables_bits: 0,
                        alias: Some("Contact".into()),
                    },
                },
                optional: false,
                allow_dead: false,
                rebind_on_despawn: true,
            }],
            stages: vec![
                QuestStageSpec {
                    id: "meet".into(),
                    terminal: false,
                    completed_status: false,
                    objectives: vec![QuestObjectiveSpec {
                        id: "arrive".into(),
                        description: "Enter pier zone".into(),
                        optional: false,
                    }],
                    on_enter: vec![
                        QuestActionSpec::SetBlip {
                            blip_id: "meet_blip".into(),
                            target_alias: Some("vip_contact".into()),
                            position: [10.0, 20.0, 0.0],
                            sprite: 1,
                            color: 2,
                            label: "Meet Contact".into(),
                        },
                        QuestActionSpec::SetDoorLocked {
                            door_hash: 0xABCD,
                            locked: true,
                        },
                    ],
                    on_exit: vec![QuestActionSpec::RemoveBlip {
                        blip_id: "meet_blip".into(),
                    }],
                    transitions: vec![QuestTransitionSpec {
                        to_stage: "vault".into(),
                        trigger: QuestTriggerKind::EnterZone {
                            zone_id: "pier".into(),
                        },
                        conditions: vec![],
                    }],
                },
                QuestStageSpec {
                    id: "vault".into(),
                    terminal: true,
                    completed_status: true,
                    objectives: vec![],
                    on_enter: vec![
                        QuestActionSpec::SetDoorLocked {
                            door_hash: 0xABCD,
                            locked: false,
                        },
                        QuestActionSpec::AdjustCashCents {
                            delta_cents: 50_000,
                        },
                    ],
                    on_exit: vec![],
                    transitions: vec![],
                },
            ],
        });
        assert!(quests.start_quest("heist_intro", 100.0, false));

        let mut world = WorldSnapshot {
            tick: 1,
            game_clock_sec: 100.0,
            ..Default::default()
        };
        let mut vip = make_actor(5, 707, ActorStateFlags::empty());
        vip.archetype_hash = 0xDEAD_BEEF;
        vip.outfit_hash = 0x9999;
        world.actors.push(vip);

        let out1 = quests.tick(&world, &sim.registry, &sim.snapshot_read_view(), &[]);
        assert!(out1.commands.iter().any(|c| matches!(
            c,
            SceneCommand::WorldFx(backlot_bridge::WorldFxCommand::SetBlip { target_entity: Some(h), .. }) if h.raw == 5
        )));

        // Despawn & respawn VIP on a new handle -> DynamicAlias rebinds transparently.
        world.actors.clear();
        let _ = quests.tick(&world, &sim.registry, &sim.snapshot_read_view(), &[]);
        assert!(quests.state("heist_intro").unwrap().aliases["vip_contact"].live_handle.is_none());

        let mut vip2 = make_actor(9, 707, ActorStateFlags::empty());
        vip2.archetype_hash = 0xDEAD_BEEF;
        vip2.outfit_hash = 0x9999;
        world.actors.push(vip2);
        let out2 = quests.tick(
            &world,
            &sim.registry,
            &sim.snapshot_read_view(),
            &[QuestEventInput::ZoneEntered("pier".into())],
        );
        assert_eq!(quests.state("heist_intro").unwrap().current_stage, "vault");
        assert!(quests.state("heist_intro").unwrap().completed);
        assert_eq!(
            quests.state("heist_intro").unwrap().aliases["vip_contact"].live_handle,
            Some(EntityHandle::new(9, 1))
        );
        assert!(out2.stage_changes.len() == 1);
    }

    #[test]
    fn schedule_evaluator_handles_midnight_wraparound_and_yields_to_scene_lease() {
        let mut eval = ScheduleEvaluator::new();
        eval.register_schedule(ActorScheduleSpec {
            actor_seed: 55,
            windows: vec![
                ScheduleWindow {
                    id: "night_guard".into(),
                    start_sec_of_day: 22 * 3600,
                    end_sec_of_day: 6 * 3600,
                    priority: 10,
                    package: AiPackageKind::Guard {
                        anchor_pos: [10.0, 20.0, 0.0],
                        radius_m: 8.0,
                        engage_hostiles: true,
                    },
                },
                ScheduleWindow {
                    id: "day_sandbox".into(),
                    start_sec_of_day: 6 * 3600,
                    end_sec_of_day: 22 * 3600,
                    priority: 10,
                    package: AiPackageKind::Sandbox {
                        anchor_pos: [0.0, 0.0, 0.0],
                        radius_m: 4.0,
                        scenario_tag: "smoke_bench".into(),
                    },
                },
            ],
        });

        let npc = EntityHandle::new(3, 1);
        let mut world = WorldSnapshot {
            tick: 1,
            sim_time_sec: 1.0,
            time_of_day_sec: 23 * 3600,
            ..Default::default()
        };
        world.actors.push(make_actor(3, 55, ActorStateFlags::empty()));

        let mut leases = backlot_stage::EntityLeaseRegistry::new();
        let mut cmds = Vec::new();
        eval.tick(&world, &mut leases, &mut cmds);
        assert_eq!(eval.active_window_id(55), Some("night_guard"));
        assert!(cmds.iter().any(|c| matches!(
            c,
            SceneCommand::Ped(backlot_bridge::PedCommand::GuardPosition { ped, .. }) if *ped == npc
        )));

        // Advance to 01:00 (still in midnight wraparound window).
        cmds.clear();
        world.tick = 2;
        world.sim_time_sec = 2.0;
        world.time_of_day_sec = 3600;
        eval.tick(&world, &mut leases, &mut cmds);
        assert_eq!(eval.active_window_id(55), Some("night_guard"));
        assert!(cmds.is_empty(), "edge-triggered should not re-emit inside same window");

        // Switch to day_sandbox (08:00), then preempt with a FullBodyScene lease.
        world.time_of_day_sec = 8 * 3600;
        eval.tick(&world, &mut leases, &mut cmds);
        assert_eq!(eval.active_window_id(55), Some("day_sandbox"));

        leases
            .acquire(
                npc,
                hash_canonical_str("test.scene"),
                backlot_stage::LeaseScope::FullBodyScene,
                100,
                None,
                backlot_stage::EmergencyReleaseMask::empty(),
                &mut cmds,
            )
            .unwrap();
        cmds.clear();
        eval.tick(&world, &mut leases, &mut cmds);
        assert!(eval.active_window_id(55).is_none());
        assert!(cmds.is_empty());
    }
}
