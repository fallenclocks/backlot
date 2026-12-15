use super::*;
use crate::manifest::parse_manifest_toml;

fn tonic_fixture(looping: bool) -> (PackManifest, BclipLibrary) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care");
    let mut pack =
        parse_manifest_toml(&std::fs::read_to_string(dir.join("manifest.toml")).unwrap()).unwrap();
    let mut clips = BclipLibrary::new();
    clips
        .load_dir_for_pack(
            &pack.pack.id,
            &dir,
            pack.assets.clips_dir.as_deref().unwrap_or("clips"),
        )
        .unwrap();
    let index = pack
        .scenes
        .iter()
        .position(|s| s.id == "tonic_care_feed")
        .unwrap();
    let scene = &mut pack.scenes[index];
    let node = scene
        .nodes
        .iter_mut()
        .find(|n| n.id == scene.entry_node)
        .unwrap();
    // Disable looping only in the release fixture. This exercises both
    // authored 0.45 s fades and leaves all weights and clip keys intact.
    node.looping = looping;
    for role in ["initiator", "target"] {
        let clip = node.clips.iter().find(|c| c.role == role).unwrap();
        let path = clip.bclip_path.as_deref().unwrap();
        let loaded = clips.get_for_pack(Some(&pack.pack.id), path).unwrap();
        assert!(!loaded.tracks.is_empty(), "{path} has no tracks");
    }
    (pack, clips)
}

fn simulate(
    pack: &PackManifest,
    clips: &BclipLibrary,
    giver: usize,
    receiver: usize,
    fps: u32,
) -> AuditPairResult {
    let scene = pack
        .scenes
        .iter()
        .find(|s| s.id == "tonic_care_feed")
        .unwrap();
    let config = AuditConfig {
        fps,
        stage1_ik_layer: true,
        canonical_pelvis: true,
        blend_clearance: true,
        sample_stride_ticks: 1,
        ..AuditConfig::default()
    };
    let builds = canonical_audit_builds();
    audit_single_pair(
        std::slice::from_ref(pack),
        &pack.pack.id,
        scene,
        resolve_scene_profile(scene, config.profile),
        Some(clips),
        &builds[giver],
        Some(&builds[receiver]),
        false,
        &config,
    )
}

#[test]
fn blend_preview_keeps_the_first_judged_grip_clear_across_sample_rates() {
    let (pack, clips) = tonic_fixture(true);
    // With the shortest giver and tallest receiver the first shoulder
    // swing brings the grip into tracking range at tick 172 at 120 Hz.
    // The original approach goal still allowed the hand through the plane.
    for (fps, first) in [(30, 44), (60, 87), (120, 172)] {
        let pair = simulate(&pack, &clips, 0, 4, fps);
        assert!(pair.passed, "{fps} Hz: {:?}", pair.issues);
        assert!(pair.ticks_simulated > first);
        assert_eq!(pair.keyframes.len() as u64, pair.ticks_simulated);
        for tick in first..=pair.ticks_simulated {
            let frame = &pair.keyframes[tick as usize - 1];
            assert_eq!(frame.tick, tick);
            let giver = frame.poses.iter().find(|p| p.role == "initiator").unwrap();
            assert!(
                frame
                    .judged_gaps_mm
                    .get(&(giver.actor, SKEL_R_HAND))
                    .is_some_and(|g| *g >= 0.0),
                "{fps} Hz: missing or negative gap at tick {tick}"
            );
        }
    }
}

#[test]
fn blend_preview_preserves_tonic_grip_and_smooths_the_five_affected_reaches() {
    let (pack, clips) = tonic_fixture(true);
    // Regressions from #48. Keep the first judged sample of each hold and
    // bound the wrist's second difference over the whole approach, including
    // contact with the chest well before the hand reaches the entry plane.
    for (giver, recipient, first, limit_mm) in [
        (0, 1, 88, 6.5),
        (0, 2, 86, 11.0),
        (0, 3, 86, 5.9),
        (0, 4, 87, 10.0),
        (1, 4, 86, 5.5),
    ] {
        let pair = simulate(&pack, &clips, giver, recipient, 60);
        assert!(pair.passed, "{giver}->{recipient}: {:?}", pair.issues);
        let mut positions = Vec::new();
        for frame in &pair.keyframes {
            let actor = frame.poses.iter().find(|p| p.role == "initiator").unwrap();
            if frame.tick >= first {
                assert!(
                    frame
                        .judged_gaps_mm
                        .get(&(actor.actor, SKEL_R_HAND))
                        .is_some_and(|g| *g >= 0.0),
                    "missing or negative gap at tick {} for {giver}->{recipient}",
                    frame.tick
                );
            }
            if (60..=95).contains(&frame.tick) {
                positions.push(bone_pos(&actor.bones, SKEL_R_HAND).unwrap());
            }
        }
        assert_eq!(positions.len(), 36);
        assert!(pair.ticks_simulated > first);
        for s in positions.windows(2) {
            assert!(
                s[0].distance(s[1]) < 0.030,
                "{giver}->{recipient}: wrist jump"
            );
        }
        for s in positions.windows(3) {
            let acceleration_mm = ((s[2] - s[1]) - (s[1] - s[0])).length() * 1000.0;
            assert!(
                acceleration_mm < limit_mm,
                "{giver}->{recipient}: {acceleration_mm} mm/tick²"
            );
        }
    }
}

#[test]
fn tonic_care_blend_preview_releases_the_grip_smoothly() {
    let (pack, clips) = tonic_fixture(false);
    for (receiver, tail) in [(2, 21), (4, 20)] {
        let pair = simulate(&pack, &clips, 0, receiver, 60);
        let label = &pair.target_build;
        let samples: Vec<_> = pair
            .keyframes
            .iter()
            .filter(|frame| frame.node_id == "tonic_feed_loop")
            .map(|frame| {
                let giver = frame.poses.iter().find(|p| p.role == "initiator").unwrap();
                let weight = frame
                    .effector_weights
                    .get(&(giver.actor, SKEL_R_HAND))
                    .copied();
                (
                    frame.tick,
                    weight,
                    bone_pos(&giver.bones, SKEL_R_HAND).unwrap(),
                )
            })
            .collect();
        // Measure the entire falling edge, including the tracking gate. A missing
        // effector at teardown must never count as a low-weight release sample.
        let held = samples
            .iter()
            .rposition(|s| s.1.is_some_and(|w| w >= 0.999))
            .expect("missing full-weight grip");
        let last = samples.iter().rposition(|s| s.1.is_some()).unwrap();
        let exit = &samples[held..=last];
        assert!(exit.len() >= 18, "{label}: only {} exit frames", exit.len());
        assert!(
            samples[last].1.is_some_and(|w| w > 0.0 && w < 0.1),
            "{label}: incomplete release at {:?}",
            samples[last]
        );
        assert!(
            samples[held].2.distance(samples[last].2) > 0.05,
            "{label}: wrist did not withdraw"
        );
        // The authored release covers >800 mm in 26 steps. The unchanged
        // 30 mm approach limit is below the mean withdrawal speed here.
        // Check the peak against the actual displacement and duration.
        let mean = samples[held].2.distance(samples[last].2) / (exit.len() - 1) as f32;
        let first_tick = samples[held].0;
        let last_judged = samples[last].0 - tail;
        assert!(last_judged > first_tick);
        for frame in pair
            .keyframes
            .iter()
            .filter(|f| (first_tick..=last_judged).contains(&f.tick))
        {
            let actor = frame.poses.iter().find(|p| p.role == "initiator").unwrap();
            assert!(
                frame
                    .judged_gaps_mm
                    .get(&(actor.actor, SKEL_R_HAND))
                    .is_some_and(|g| *g >= 0.0),
                "{label}: missing or negative release gap at {}",
                frame.tick
            );
        }
        for step in exit.windows(2) {
            let [(tick, Some(weight), wrist), (next, Some(lower), moved)] = step else {
                panic!("{label}: lost effector during release {step:?}");
            };
            assert_eq!(*next, tick + 1);
            assert!(lower < weight, "{label}: non-falling release {step:?}");
            assert!(
                wrist.distance(*moved) < 2.25 * mean,
                "{label}: wrist jump {step:?}"
            );
        }
        assert!(pair
            .min_hand_to_entry_clearance_mm
            .is_some_and(|gap| gap >= 0.0));
        assert!(pair.passed, "{label}: {:?}", pair.issues);
    }
}
