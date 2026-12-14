//! Rotation-only contact fitting in the original shared coordinate system.
//! Both pelvis headings and their initial XY offsets are still present here.
use crate::{
    bclip::{smootherstep01, Bclip},
    body_proxy::{capsule_vs_capsule, OrientedCapsule},
    ik::solve_two_bone_ik,
    pose_eval::normalize_pelvis_translation,
};
use backlot_bridge::{bones::*, BonePoseOverride, SkeletonMetrics};
use glam::{Quat, Vec3};

#[derive(Clone, Copy)]
pub(crate) struct Actor<'a> {
    pub clip: &'a Bclip,
    pub metrics: SkeletonMetrics,
    pub origin: Vec3,
}

const SPINE: [u16; 5] = [
    SKEL_PELVIS,
    SKEL_SPINE0,
    SKEL_SPINE1,
    SKEL_SPINE2,
    SKEL_SPINE3,
];
const ARMS: [[u16; 4]; 2] = [
    [
        SKEL_L_CLAVICLE,
        SKEL_L_UPPER_ARM,
        SKEL_L_FOREARM,
        SKEL_L_HAND,
    ],
    [
        SKEL_R_CLAVICLE,
        SKEL_R_UPPER_ARM,
        SKEL_R_FOREARM,
        SKEL_R_HAND,
    ],
];

#[derive(Clone, Copy)]
struct Joint {
    source: Vec3,
    native: Vec3,
    rotation: Quat,
}

struct Rig {
    rest: [(u16, Vec3); 22],
    chest: Joint,
    localized: bool,
}

fn pose(poses: &[BonePoseOverride], id: u16) -> Option<(Vec3, Quat)> {
    let p = poses.iter().find(|p| p.bone_id == id)?;
    let t = Vec3::from_array(p.local_translation?);
    let q = Quat::from_array(p.local_rotation?);
    (t.is_finite() && q.is_normalized()).then_some((t, q))
}

impl Rig {
    fn new(
        metrics: SkeletonMetrics,
        origin: Vec3,
        height: u16,
        poses: &[BonePoseOverride],
    ) -> Option<Self> {
        let (t, rotation) = pose(poses, SKEL_PELVIS)?;
        let z = metrics.pelvis_height_mm as f32 * 0.001;
        // Shared-origin motion is already in metres, including on unequal rigs.
        let native = origin
            + Vec3::from_array(normalize_pelvis_translation(
                (t - origin).to_array(),
                z,
                1.0,
            ));
        let mut rig = Self {
            rest: default_biped_rest_positions(metrics),
            localized: height == 0,
            chest: Joint {
                source: t + Vec3::Z * (height as f32 * 0.001),
                native,
                rotation,
            },
        };
        for &id in &SPINE[1..] {
            rig.chest = rig.child(poses, rig.chest, id)?;
        }
        Some(rig)
    }

    fn child(&self, poses: &[BonePoseOverride], parent: Joint, id: u16) -> Option<Joint> {
        let (t, q) = if self.localized {
            let q = poses.iter().find(|p| p.bone_id == id)?.local_rotation?;
            (Vec3::ZERO, Quat::from_array(q))
        } else {
            pose(poses, id)?
        };
        let rest = |bone| self.rest.iter().find(|p| p.0 == bone).map(|p| p.1);
        let offset = rest(id)? - rest(bone_parent_id(id)?)?;
        // The bridge changes the hanging arm basis to the canonical +/- X axis.
        let offset = match id {
            SKEL_L_FOREARM | SKEL_L_HAND => Vec3::X * offset.length(),
            SKEL_R_FOREARM | SKEL_R_HAND => Vec3::NEG_X * offset.length(),
            _ => offset,
        };
        Some(Joint {
            source: parent.source + parent.rotation * t,
            native: parent.native + parent.rotation * offset,
            rotation: (parent.rotation * q).normalize(),
        })
    }
}

fn capsule(a: Vec3, b: Vec3, radius: f32) -> OrientedCapsule {
    OrientedCapsule {
        start: a.to_array(),
        end: b.to_array(),
        radius,
    }
}

pub(crate) fn fit(
    poses: &mut [BonePoseOverride],
    actor: Actor<'_>,
    partner: Actor<'_>,
    time: f32,
    looping: bool,
) -> Option<EntryGuard> {
    let rig = Rig::new(
        actor.metrics,
        actor.origin,
        actor.clip.header.source_pelvis_height_mm()?,
        poses,
    )?;
    let (_, _, frames) = partner.clip.sample_frames(time, looping);
    let mut spine = [BonePoseOverride::new(0, None, None, 0.0); 7];
    let mut tracks = partner.clip.sample_tracks(frames, |id| {
        SPINE.contains(&id) || matches!(id, SKEL_HEAD | SKEL_NECK_1)
    });
    for p in &mut spine {
        *p = tracks.next()?;
    }
    let other = Rig::new(
        partner.metrics,
        partner.origin,
        partner.clip.header.source_pelvis_height_mm()?,
        &spine,
    )?;
    let neck = other.child(&spine, other.chest, SKEL_NECK_1)?;
    let head = other.child(&spine, neck, SKEL_HEAD)?;
    // Same head and arm envelopes as ActorBodyVolume.
    let skull = capsule(
        neck.native.lerp(head.native, 0.25),
        head.native + head.rotation * Vec3::Z * 0.08,
        0.095,
    );
    let radius = (actor.metrics.effective_arm_radius_mm() as f32 * 0.001).max(0.020);
    let goals = ARMS.map(|ids| fit_arm(poses, &rig, ids, head, &skull, radius));
    Some(EntryGuard {
        goals,
        toward: (partner.origin - actor.origin).normalize_or_zero(),
        metrics: actor.metrics,
        origin: actor.origin,
    })
}

fn fit_arm(
    poses: &mut [BonePoseOverride],
    rig: &Rig,
    ids: [u16; 4],
    head: Joint,
    skull: &OrientedCapsule,
    radius: f32,
) -> Option<(Vec3, f32)> {
    let [clavicle, upper, lower, hand] = ids;
    let base = rig.child(poses, rig.chest, clavicle)?;
    let shoulder = rig.child(poses, base, upper)?;
    let elbow = rig.child(poses, shoulder, lower)?;
    let wrist = rig.child(poses, elbow, hand)?;
    let residual = wrist.source - head.source;
    // Fade over one hand length outside the head/hand contact envelope.
    let weight = smootherstep01((0.34 - residual.length()) / 0.13);
    if weight <= 0.0 {
        return None;
    }

    let target = wrist.native + (head.native + residual - wrist.native).clamp_length_max(0.30);
    solve_arm(
        poses,
        ids,
        [base, shoulder, elbow, wrist],
        target,
        weight,
        Some((skull, radius)),
    )?;
    let shoulder = rig.child(poses, base, upper)?;
    let elbow = rig.child(poses, shoulder, lower)?;
    Some((rig.child(poses, elbow, hand)?.native, weight))
}

pub(crate) struct EntryGuard {
    goals: [Option<(Vec3, f32)>; 2],
    toward: Vec3,
    metrics: SkeletonMetrics,
    origin: Vec3,
}

impl EntryGuard {
    // Rotation interpolation can sweep past the contact plane even when
    // both endpoints are clear. Keep the approaching wrist on the near side.
    pub(crate) fn constrain(self, poses: &mut [BonePoseOverride], heading: Quat) {
        let Some(rig) = Rig::new(self.metrics, Vec3::ZERO, 0, poses) else {
            return;
        };
        let toward = heading.conjugate() * self.toward;
        for (ids, goal) in ARMS.into_iter().zip(self.goals) {
            let Some((goal, weight)) = goal else { continue };
            let goal = heading.conjugate() * (goal - self.origin);
            let Some(base) = rig.child(poses, rig.chest, ids[0]) else {
                continue;
            };
            let Some(shoulder) = rig.child(poses, base, ids[1]) else {
                continue;
            };
            let Some(elbow) = rig.child(poses, shoulder, ids[2]) else {
                continue;
            };
            let Some(wrist) = rig.child(poses, elbow, ids[3]) else {
                continue;
            };
            let advance = (wrist.native - goal).dot(toward);
            let below = smootherstep01((goal.z - wrist.native.z) / 0.20);
            // Round the clamp over a palm width. A hard threshold produces a
            // derivative jump near full reach; release the buffer at the goal.
            let d = advance + 0.055 * below;
            let width = 0.06;
            let excess = if d >= width {
                d
            } else {
                (d + width).max(0.0).powi(2) / (4.0 * width)
            };
            let strength = weight * smootherstep01(wrist.native.distance(goal) / 0.015);
            if excess > 0.0 && strength > 0.0 {
                let target = wrist.native - toward * excess.min(0.22);
                solve_arm(
                    poses,
                    ids,
                    [base, shoulder, elbow, wrist],
                    target,
                    strength,
                    None,
                );
            }
        }
    }
}

fn solve_arm(
    poses: &mut [BonePoseOverride],
    ids: [u16; 4],
    [base, shoulder, elbow, wrist]: [Joint; 4],
    mut target: Vec3,
    weight: f32,
    clearance: Option<(&OrientedCapsule, f32)>,
) -> Option<()> {
    let [_, upper, lower, hand] = ids;
    let root = shoulder.native;
    let a = elbow.native - root;
    let b = wrist.native - elbow.native;
    let mut mid = elbow.native;
    let mut end = wrist.native;
    // Project the hand and forearm off the head, then re-solve at fixed lengths.
    // Transport the bend plane through the wrist swing to avoid pole reversals.
    let from = (a + b).try_normalize()?;
    for _ in 0..4 {
        let swing = Quat::from_rotation_arc(from, (target - root).try_normalize()?);
        let solved = solve_two_bone_ik(root, target, root + swing * a, a.length(), b.length());
        mid = Vec3::from_array(solved.mid_joint);
        end = Vec3::from_array(solved.end_effector);
        let Some((skull, radius)) = clearance else {
            break;
        };
        let tip = end + (end - mid).try_normalize()? * 0.035;
        let mut push = Vec3::ZERO;
        for part in [
            capsule(mid, end, (radius * 0.84).max(0.018)),
            capsule(end, tip, (radius * 0.72).max(0.016)),
        ] {
            let hit = capsule_vs_capsule(&part, skull);
            let n = Vec3::from_array(hit.normal);
            push += n * (0.002 - hit.signed_distance_m - push.dot(n)).max(0.0);
        }
        if push.length_squared() < 1e-8 {
            break;
        }
        target = end + push;
    }
    let align = |old: Vec3, new: Vec3, rotation: Quat| {
        let swing = Quat::from_rotation_arc(old.normalize(), new.normalize());
        (Quat::IDENTITY.slerp(swing, weight) * rotation).normalize()
    };
    let u = align(a, mid - root, shoulder.rotation);
    let f = align(b, end - mid, elbow.rotation);
    let local = [
        base.rotation.conjugate() * u,
        u.conjugate() * f,
        f.conjugate() * wrist.rotation,
    ];
    if !local.iter().all(|q| q.is_normalized()) {
        return None;
    }
    for (id, q) in [upper, lower, hand].into_iter().zip(local) {
        poses.iter_mut().find(|p| p.bone_id == id)?.local_rotation = Some(q.normalize().to_array());
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bclip::{BclipFlags, BclipHeader, BclipTrack, BCLIP_VERSION};
    use backlot_bridge::TransformPod;

    fn clip(pelvis: Vec3) -> Bclip {
        let tracks: Vec<_> = [
            (SKEL_PELVIS, pelvis, Quat::IDENTITY),
            (SKEL_SPINE0, Vec3::Z * 0.102, Quat::IDENTITY),
            (SKEL_SPINE1, Vec3::Z * 0.1275, Quat::IDENTITY),
            (SKEL_SPINE2, Vec3::Z * 0.1275, Quat::IDENTITY),
            (SKEL_SPINE3, Vec3::Z * 0.153, Quat::IDENTITY),
            (SKEL_NECK_1, Vec3::Z * 0.08, Quat::IDENTITY),
            (SKEL_HEAD, Vec3::Z * 0.11, Quat::IDENTITY),
            (SKEL_L_CLAVICLE, Vec3::X * 0.07, Quat::IDENTITY),
            (SKEL_L_UPPER_ARM, Vec3::X * 0.13, Quat::IDENTITY),
            (
                SKEL_L_FOREARM,
                Vec3::X * 0.22,
                Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            ),
            (SKEL_L_HAND, Vec3::X * 0.24, Quat::from_rotation_x(0.6)),
        ]
        .into_iter()
        .map(|(bone_id, t, q)| BclipTrack {
            bone_id,
            translations: Some(vec![t.to_array(); 2]),
            rotations: Some(vec![q.to_array(); 2]),
        })
        .collect();
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::TPOSE_REFERENCE,
                fps: 1,
                bone_count: tracks.len() as u16,
                frame_count: 2,
                marker_count: 0,
                reserved: 950,
                duration_ms: 1000,
                clip_id_hash: 1,
            },
            tracks,
            root_motion: None,
            markers: Vec::new(),
        }
    }

    fn actor(clip: &Bclip) -> Actor<'_> {
        Actor {
            clip,
            metrics: SkeletonMetrics::preset_average(),
            origin: Vec3::from_array(clip.tracks[0].translations.as_ref().unwrap()[0]).with_z(0.0),
        }
    }

    // Independently replay through the bridge's hanging-arm rest basis.
    fn native_hand(mut poses: Vec<BonePoseOverride>) -> TransformPod {
        let metrics = SkeletonMetrics::preset_average();
        for p in &mut poses {
            p.local_translation = (p.bone_id == SKEL_PELVIS).then_some([0., 0., 0.95]);
        }
        retarget_tpose_overrides_to_default_biped(metrics, &mut poses);
        solve_fk_world_bones(TransformPod::IDENTITY, metrics, &poses)
            .into_iter()
            .find(|p| p.0 == SKEL_L_HAND)
            .unwrap()
            .1
    }

    #[test]
    fn shared_excursion_stays_in_metres_across_statures() {
        let anchor = Vec3::new(0.15, 0.28, 0.0);
        let displacement = Vec3::new(0.12, -0.07, 0.09);
        let start = clip(anchor).sample(0.0);
        let moved = clip(anchor + displacement).sample(0.0);
        for metrics in [
            SkeletonMetrics::preset_5ft0(),
            SkeletonMetrics::preset_6ft5(),
        ] {
            let chest = |poses: &[_]| Rig::new(metrics, anchor, 950, poses).unwrap().chest.native;
            let observed = chest(&moved.bone_poses) - chest(&start.bone_poses);
            assert!(observed.distance(displacement) < 1e-6);
        }
    }

    #[test]
    fn bent_arm_recovers_partner_contact_and_keeps_hand_orientation() {
        let a = clip(Vec3::ZERO);
        // Source shoulder at (.20,0,1.46), wrist at (.42,.24,1.46).
        // Longer native segments put the uncorrected hand inside the skull.
        let b = clip(Vec3::new(0.58, 0.24, -0.19));
        let mut poses = a.sample(0.5).bone_poses;
        let before = native_hand(poses.clone());
        let head = Vec3::new(0.58, 0.24, 1.46);
        assert!(before.position_vec3().distance(head) < 0.10);
        fit(&mut poses, actor(&a), actor(&b), 0.5, false).unwrap();
        let after = native_hand(poses);
        assert!(after.position_vec3().distance(head - Vec3::X * 0.16) < 0.001);
        assert!(after.rotation_quat().dot(before.rotation_quat()).abs() > 0.99999);
    }

    #[test]
    fn entry_guard_keeps_sweeping_hand_on_near_side_without_twisting_it() {
        let a = clip(Vec3::ZERO);
        let b = clip(Vec3::new(0.58, 0.24, -0.19));
        let mut poses = a.sample(0.5).bone_poses;
        let guard = fit(&mut poses, actor(&a), actor(&b), 0.5, false).unwrap();
        let toward = guard.toward;
        let goal = guard.goals[0].unwrap().0;
        let mut entering = a.sample(0.5).bone_poses;
        for p in &mut entering {
            if p.bone_id != SKEL_PELVIS {
                p.local_translation = None;
            }
        }
        let before = native_hand(entering.clone());
        assert!((before.position_vec3() - goal).dot(toward) > 0.1);
        guard.constrain(&mut entering, Quat::IDENTITY);
        let after = native_hand(entering);
        assert!((after.position_vec3() - goal).dot(toward).abs() < 0.001);
        assert!(after.rotation_quat().dot(before.rotation_quat()).abs() > 0.99999);
    }

    #[test]
    fn paired_entry_reconstructs_native_rest_before_settling_arms() {
        use crate::inertialize::ActorInertializer;
        let skel = SkeletonMetrics::preset_average();
        let live = solve_fk_world_bones(TransformPod::IDENTITY, skel, &[]);
        let hand = live.iter().find(|p| p.0 == SKEL_L_HAND).unwrap().1;
        let mut target = clip(Vec3::ZERO).sample(0.0).bone_poses;
        for p in &mut target {
            if p.bone_id != SKEL_PELVIS {
                p.local_translation = None;
            }
        }
        let mut init = ActorInertializer::default();
        init.capture_shared_entry(&live, TransformPod::IDENTITY, skel, &target, 0.19);
        let start = native_hand(init.apply_with_upper_body_half_life(&target, 0.0, Some(0.30)));
        assert!(start.position_vec3().distance(hand.position_vec3()) < 1e-5);
        assert!(start.rotation_quat().dot(hand.rotation_quat()).abs() > 0.99999);
    }

    #[test]
    fn distant_or_incomplete_samples_are_untouched() {
        let a = clip(Vec3::ZERO);
        let mut poses = a.sample(0.5).bone_poses;
        let original = poses.clone();
        let far = clip(Vec3::Y * 1.2);
        fit(&mut poses, actor(&a), actor(&far), 0.5, false).unwrap();
        assert_eq!(poses, original);
        let mut near = clip(Vec3::new(0.58, 0.24, -0.19));
        near.tracks.retain(|p| p.bone_id != SKEL_NECK_1);
        assert!(fit(&mut poses, actor(&a), actor(&near), 0.5, false).is_none());
        assert_eq!(poses, original);
    }

    #[test]
    fn filtered_tracks_match_full_pose_across_clamps_and_loop_seams() {
        let mut a = clip(Vec3::ZERO);
        a.tracks[0].translations.as_mut().unwrap()[1] = [0.3, 0.4, 0.1];
        a.tracks[0].rotations.as_mut().unwrap()[1] = Quat::from_rotation_z(-0.4).to_array();
        for looping in [false, true] {
            for t in [-0.2, 0.0, 0.35, 0.99, 1.0, 1.6] {
                let full = a.sample_with_looping(t, looping);
                let (_, _, frames) = a.sample_frames(t, looping);
                let selected = a.sample_tracks(frames, |id| SPINE.contains(&id));
                assert!(selected.eq(full
                    .bone_poses
                    .into_iter()
                    .filter(|p| SPINE.contains(&p.bone_id))));
            }
        }
    }
}
