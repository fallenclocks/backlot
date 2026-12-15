//! Playback through the real scene runner at several sample rates. Tests
//! preserve failure signals. None promote a proxy to observed game output.
use super::*;
use crate::contact_diagnostics::{Source, State};
use crate::manifest::parse_manifest_toml;

fn load(dir: &str, id: &str) -> (PackManifest, BclipLibrary) {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs")
        .join(dir)
        .join("packs")
        .join(format!("backlot.poc.{id}"));
    let pack =
        parse_manifest_toml(&std::fs::read_to_string(root.join("manifest.toml")).unwrap()).unwrap();
    let mut clips = BclipLibrary::new();
    clips
        .load_dir_for_pack(
            &pack.pack.id,
            &root,
            pack.assets.clips_dir.as_deref().unwrap_or("clips"),
        )
        .unwrap();
    for scene in &pack.scenes {
        let mut tracks = 0;
        for path in scene
            .nodes
            .iter()
            .flat_map(|n| &n.clips)
            .filter_map(|c| c.bclip_path.as_deref())
        {
            let clip = clips
                .get_for_pack(Some(&pack.pack.id), path)
                .expect("required animation");
            assert!(!clip.tracks.is_empty());
            tracks += 1;
        }
        assert!(tracks > 0, "missing motion in {}", scene.id);
    }
    (pack, clips)
}

#[test]
fn composed_motion_keeps_the_same_verdict_at_every_traced_tick() {
    let builds = canonical_audit_builds();
    for (dir, id) in [
        ("tonic-care", "tonic-care"),
        ("corridor-qa", "corridor-qa"),
        ("custom-body-qa", "custom-body-qa"),
        ("floss-emote", "floss"),
    ] {
        let (pack, clips) = load(dir, id);
        for scene in &pack.scenes {
            for (fps, i, j) in [(30, 0, 4), (60, 1, 1), (120, 4, 0)] {
                let run = |contact_trace, canonical_pelvis| {
                    let cfg = AuditConfig {
                        fps,
                        max_ticks: fps as u64 * 10,
                        contact_trace,
                        stage1_ik_layer: true,
                        canonical_pelvis,
                        blend_clearance: true,
                        capture_keyframes: false,
                        ..Default::default()
                    };
                    audit_single_pair(
                        std::slice::from_ref(&pack),
                        &pack.pack.id,
                        scene,
                        resolve_scene_profile(scene, cfg.profile),
                        Some(&clips),
                        &builds[i],
                        (scene.roles.len() > 1).then_some(&builds[j]),
                        false,
                        &cfg,
                    )
                };
                let baseline = run(false, true);
                let mut recording = run(true, true);
                let trace = recording.contact_trace.take().expect("scene must start");
                assert_eq!(
                    baseline, recording,
                    "{} at {fps} Hz changed under observation",
                    scene.id
                );
                assert_eq!(trace.fps, fps);
                assert!(
                    !trace.supports.is_empty(),
                    "{} did not reach playback",
                    scene.id
                );
                for role in &scene.roles {
                    let rows = trace
                        .supports
                        .iter()
                        .filter(|r| r.role == role.slot)
                        .collect::<Vec<_>>();
                    assert!(rows.len() > 2 && rows.windows(2).all(|w| w[1].tick == w[0].tick + 1));
                    assert!(
                        rows.iter().any(|r| !r.base_weights.is_empty()),
                        "{} lost the clip layer",
                        scene.id
                    );
                    assert!(rows
                        .iter()
                        .all(|r| r.composed_feet_m.iter().all(Option::is_some)));
                }
                for row in &trace.contacts {
                    assert_eq!(row.measurement.source, Source::OfflineFk);
                    assert!(matches!(
                        row.measurement.state,
                        State::Inactive | State::Measured | State::Unreachable
                    ));
                    if let Some(d) = row.solver {
                        assert_eq!(d.target_world_m, row.target_world_m);
                        assert_eq!(d.source_offset_local_m, row.source_offset_local_m);
                        assert!(d.residual_mm().is_finite());
                    }
                }
                if dir == "tonic-care" {
                    assert!(
                        trace.contacts.iter().any(|r| r.solver.is_some()),
                        "no hand solves"
                    );
                    assert!(trace.worst().is_some());
                }
                if dir == "floss-emote" {
                    // Worst slide on 3aa7211 for the (rate, build) rows above.
                    // This moving stance still fails the original 85 mm/s gate.
                    // Guard improvements even where the overall verdict is red.
                    let previous = match (fps, i) {
                        (30, 0) => 727.1885,
                        (60, 1) => 864.0546,
                        (120, 4) => 963.4603,
                        _ => unreachable!("missing moving-stance baseline"),
                    };
                    assert!(
                        recording.max_foot_skate_mm_s <= previous,
                        "foot slide regressed at {fps} Hz to {} mm/s",
                        recording.max_foot_skate_mm_s
                    );
                }
                if fps == 60 && dir == "corridor-qa" {
                    let control = run(false, false);
                    assert!(
                        control.max_foot_skate_mm_s > AuditBudgets::default().max_foot_skate_mm_s,
                        "review the uncorrected foot-skate control if the solver changes"
                    );
                    assert!(
                        recording.passed
                            && recording.max_foot_skate_mm_s <= AuditBudgets::default().max_foot_skate_mm_s,
                        "canonical pelvis blend lost a world foot pin"
                    );
                }
            }
        }
    }
}

#[test]
fn independent_hand_contacts_have_distinct_goals_and_preserve_generation() {
    let mut pack = super::tests::hand_goal_pack();
    let mut other = pack.scenes[0].nodes[0].ik_pins[0].clone();
    other.limb = IkLimb::LeftHand;
    other.offset_local = [0.1, 0., 0.];
    pack.scenes[0].nodes[0].ik_pins.push(other);
    let cfg = AuditConfig {
        contact_trace: true,
        initial_separation_m: 0.35,
        stage1_ik_layer: true,
        ..Default::default()
    };
    let audit = audit_scene(
        std::slice::from_ref(&pack),
        &pack.pack.id,
        &pack.scenes[0],
        None,
        &cfg,
    );
    for pair in audit.pairs {
        let trace = pair.contact_trace.unwrap();
        let r = trace
            .contacts
            .iter()
            .find(|c| c.bone == SKEL_R_HAND && c.solver.is_some())
            .unwrap();
        let l = trace
            .contacts
            .iter()
            .find(|c| c.bone == SKEL_L_HAND && c.tick == r.tick && c.solver.is_some())
            .unwrap();
        assert_ne!(r.target_world_m, l.target_world_m);
        assert_eq!(r.actor, l.actor);
        assert_ne!(r.actor.gen, 0);
    }
}
