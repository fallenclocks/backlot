use super::*;
use std::fs;

fn study() -> PropTrack {
    serde_json::from_str(include_str!("handoff_study.json")).unwrap()
}

#[test]
fn study_has_thirteen_shared_frames_and_continuous_support() {
    let track = study();
    let mut previous = track.keys[0].world.position_vec3();
    let mut shared = Vec::new();
    for tick in 1..=180 {
        let sample = track.sample(tick).unwrap();
        let p = sample.world.position_vec3();
        assert!(previous.distance(p) <= 0.04);
        previous = p;
        let grips = sample
            .contacts
            .iter()
            .filter(|c| c.active && c.kind != ContactKind::Support)
            .count();
        assert!(grips > 0 || tick >= 156);
        if grips == 3 {
            shared.push(tick);
        }
        if tick >= 156 {
            assert!(sample.contacts[3].active);
            assert!(p.distance(Vec3::new(0.2, 0.0, 0.75)) < 0.001);
            assert!(
                sample
                    .world
                    .rotation_quat()
                    .angle_between(glam::Quat::IDENTITY)
                    < 0.001
            );
        }
        // Independent Y-axis rotation from tools/blender/handoff_study.py.
        let angle = match tick {
            101..=113 => smooth((tick - 100) as f32 / 14.0),
            114..=126 => 1.0,
            127..=135 => 1.0 - smooth((tick - 126) as f32 / 10.0),
            _ => 0.0,
        } * 24.0_f32.to_radians();
        let (sin, cos) = angle.sin_cos();
        for (contact, [x, y, z]) in sample.contacts.iter().zip([
            [-0.044, 0.0, 0.055],
            [0.0, 0.044, 0.066],
            [0.0, -0.044, 0.066],
            [0.0, 0.0, 0.0],
        ]) {
            let target = p + Vec3::new(x * cos + z * sin, y, z * cos - x * sin);
            assert!(target.distance(Vec3::from_array(contact.target_m)) < 1e-5);
        }
    }
    assert_eq!(shared, (60..=72).collect::<Vec<_>>());
}

#[test]
fn cancel_at_every_tick_drains_fading_and_active_contacts_once() {
    let track = study();
    for tick in 1..=180 {
        let mut preview = TrackPreview::new(&track, 1).unwrap();
        let mut expected = preview.seek(tick).unwrap().clone();
        expected.contacts.retain(|c| c.weight > 0.0);
        assert!(!expected.contacts.is_empty());
        assert_eq!(preview.cancel(), Some(expected));
        assert!(preview.cancel().is_none());
        assert!(preview.seek(tick).is_err());
    }
}

#[test]
fn edits_commit_once_and_invalid_or_no_op_edits_preserve_redo() {
    let original = study();
    let mut draft = TrackDraft::new(original.clone()).unwrap();
    let mut next = original.clone();
    let c = &mut next.contacts[1];
    c.start = 54;
    c.end = 160;
    c.fade_in = 10;
    c.fade_out = 8;
    c.mode = CorrectionMode::Shared;
    next.contacts[2].mode = CorrectionMode::Spacing;
    assert!(draft.edit(next.clone()).unwrap());
    assert!(draft.undo());
    assert_eq!(draft.track(), &original);
    assert!(!draft.is_dirty());
    assert!(!draft.can_undo());
    assert!(!draft.edit(original.clone()).unwrap());
    let mut invalid = original;
    invalid.contacts[2].start = 73;
    assert!(draft.edit(invalid).is_err());
    assert!(draft.redo());
    assert_eq!(draft.track(), &next);
    assert!(draft.is_dirty());
    for tick in [49, 164] {
        assert_eq!(next.sample(tick).unwrap().contacts[1].weight, 0.5);
    }
    let sample = next.sample(65).unwrap();
    assert_eq!(sample.contacts[0].correction_m(0.1), (-0.1, 0.0));
    assert_eq!(sample.contacts[1].correction_m(0.1), (-0.05, 0.05));
    assert_eq!(sample.contacts[2].correction_m(0.1), (0.0, 0.0));
    assert_eq!(sample.contacts[2].correction_m(-0.1), (0.1, 0.0));
}

#[test]
fn invalid_transfers_and_bad_poses_are_rejected() {
    let invalid: [fn(&mut PropTrack); 8] = [
        |t| t.contacts[0].end = 50,
        |t| t.contacts[2].start = 73,
        |t| t.contacts[1].end = 72,
        |t| t.contacts[3].start = 166,
        |t| t.contacts[1].id = t.contacts[0].id.clone(),
        |t| t.keys[1].tick = 1,
        |t| t.keys[1].world.rotation = [0.0; 4],
        |t| t.contacts[1].local_m[0] = f32::NAN,
    ];
    for mutate in invalid {
        let mut track = study();
        mutate(&mut track);
        assert!(track.validate().is_err());
    }
    assert!(study().sample(0).is_err());
    assert!(study().sample(181).is_err());
}

#[test]
fn failed_autosave_preserves_history_retry_and_save_as_roundtrip() {
    let root = std::env::temp_dir().join(format!(
        "backlot-prop-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&root).unwrap();
    let blocked = root.join("overrides");
    let file = blocked.join("draft.json");
    let alternate = root.join("alternate.json");
    fs::write(&blocked, b"blocked").unwrap();
    let mut draft = TrackDraft::new(study()).unwrap();
    let mut edit = study();
    edit.contacts[1].start = 58;
    draft.edit(edit.clone()).unwrap();
    let mut later = edit.clone();
    later.contacts[2].end = 163;
    draft.edit(later).unwrap();
    assert!(draft.undo());
    let mut other = study();
    other.pack_id = "other".into();
    assert!(draft.save_as(&file).is_err());
    assert!(draft.is_dirty() && draft.can_undo() && draft.can_redo());
    assert!(draft.switch(other.clone()).is_err());
    assert!(draft.edit(other.clone()).is_err());
    assert_eq!(draft.track(), &edit);
    assert_eq!(fs::read(&blocked).unwrap(), b"blocked");
    fs::remove_file(&blocked).unwrap();
    draft.retry().unwrap();
    assert!(!draft.is_dirty());
    let restored = TrackDraft::load(&file).unwrap();
    assert_eq!(restored.track().sample(55), edit.sample(55));
    assert!(draft.redo());
    draft.retry().unwrap();
    assert_eq!(TrackDraft::load(&file).unwrap().track(), draft.track());
    assert!(draft.undo());
    assert!(draft.save_as(&blocked).is_err());
    draft.save_as(&alternate).unwrap();
    assert_eq!(TrackDraft::load(&alternate).unwrap().track(), &edit);
    draft.switch(other).unwrap();
    assert!(!draft.can_undo() && !draft.can_redo());
    assert!(draft.retry().is_err());
    fs::remove_file(&file).unwrap();
    fs::remove_file(&alternate).unwrap();
    fs::remove_dir(&blocked).unwrap();
    fs::remove_dir(&root).unwrap();
}
