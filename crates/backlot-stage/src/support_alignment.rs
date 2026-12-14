//! Offline alignment of synchronized, absolute pose clips. A root is moved once
//! for the entire take. Only explicitly enabled hands can then move per frame.
use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    bone_name_to_id, bones::*, solve_fk_world_bones_layered, SkeletonMetrics, TransformPod,
};
use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{ik::solve_two_bone_ik, pose_eval::normalize_pelvis_translation, Bclip, BclipFlags};

/// What a root correction may move. Fixed also covers seats and planted feet.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Support {
    Fixed,
    Floor,
    Free,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub role: String,
    pub scale: f32,
    /// Point left stationary by the height change, in shared scene coordinates.
    #[serde(default)]
    pub pivot_m: [f32; 3],
    pub support: Support,
    #[serde(default)]
    pub max_root_m: f32,
    #[serde(default)]
    pub max_hand_m: f32,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Anchor {
    pub role: String,
    pub bone: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Contact {
    pub a: Anchor,
    pub b: Anchor,
    pub weight: f32,
}

#[derive(Debug, Serialize)]
pub struct HandTarget {
    pub role: String,
    pub bone: String,
    pub elbow_m: [f32; 3],
    pub hand_m: [f32; 3],
    pub adjustment_mm: f32,
}

#[derive(Debug, Serialize)]
pub struct Frame {
    pub tick: u32,
    pub hands: Vec<HandTarget>,
    /// Indices match the input contacts, including repeated end effectors.
    pub before_mm: Vec<f32>,
    pub after_mm: Vec<f32>,
}

#[derive(Debug, Serialize)]
pub struct AlignmentPlan {
    pub fps: u16,
    pub root_offsets_m: BTreeMap<String, [f32; 3]>,
    pub frames: Vec<Frame>,
    pub peak_before_mm: f32,
    pub peak_after_mm: f32,
    pub rms_before_mm: f32,
    pub rms_after_mm: f32,
    pub worse_samples: usize,
    pub limited_root_count: usize,
    pub rejected_hand_targets: usize,
}

#[derive(Clone, Copy)]
struct Edge {
    a: usize,
    b: usize,
    weight: f32,
    // Difference between the current and reference gap, never the gap itself.
    drift: Vec3,
}

#[derive(Clone, Copy)]
struct Limit(Support, f32);

impl Limit {
    fn project(self, mut offset: Vec3) -> Vec3 {
        match self.0 {
            Support::Fixed => return Vec3::ZERO,
            Support::Floor => offset.z = 0.,
            Support::Free => {}
        }
        offset.clamp_length_max(self.1)
    }
}

// Projected gradient on the weighted contact graph. The largest eigenvalue
// of its Laplacian is at most twice the largest incident weight sum. Updating
// together keeps an unpinned pair symmetric and makes contact order immaterial.
fn offsets(limits: &[Limit], edges: &[Edge]) -> Vec<Vec3> {
    let mut result = vec![Vec3::ZERO; limits.len()];
    let mut degree = vec![0f32; limits.len()];
    for e in edges {
        degree[e.a] += e.weight;
        degree[e.b] += e.weight;
    }
    let step = 0.5 / degree.into_iter().fold(0., f32::max);
    let mut gradient = result.clone();
    for _ in 0..128 {
        gradient.fill(Vec3::ZERO);
        for e in edges {
            let v = (e.drift + result[e.a] - result[e.b]) * e.weight;
            gradient[e.a] += v;
            gradient[e.b] -= v;
        }
        let mut change = 0f32;
        for ((x, g), limit) in result.iter_mut().zip(&gradient).zip(limits) {
            let next = limit.project(*x - step * *g);
            change = change.max(next.distance_squared(*x));
            *x = next;
        }
        if change < 1e-14 {
            break;
        }
    }
    result
}

fn arm(bone: u16) -> Option<(u16, u16)> {
    match bone {
        SKEL_L_HAND => Some((SKEL_L_UPPER_ARM, SKEL_L_FOREARM)),
        SKEL_R_HAND => Some((SKEL_R_UPPER_ARM, SKEL_R_FOREARM)),
        _ => None,
    }
}

pub(crate) type Pose = BTreeMap<u16, Vec3>;

pub(crate) fn sample(clip: &Bclip, tick: u32) -> Pose {
    let span = clip.header.frame_count.saturating_sub(1).max(1);
    let t = (clip.header.duration_ms as f32 / 1000.) * (tick as f32 / span as f32);
    let mut pose = clip.sample_with_looping(t, false).bone_poses;
    let skel = SkeletonMetrics::preset_average();
    for ov in &mut pose {
        if ov.bone_id == SKEL_PELVIS {
            ov.local_translation = ov
                .local_translation
                .map(|p| normalize_pelvis_translation(p, skel.pelvis_height_mm as f32 / 1000., 1.));
        }
    }
    solve_fk_world_bones_layered(TransformPod::IDENTITY, skel, &[(&pose, false, 1.)])
        .into_iter()
        .map(|(id, t)| (id, t.position_vec3()))
        .collect()
}

fn validate(roles: &[Role], clips: &[Bclip], contacts: &[Contact]) -> Result<(), String> {
    if roles.len() != clips.len()
        || !(2..=16).contains(&roles.len())
        || !(1..=64).contains(&contacts.len())
    {
        return Err("expected 2..16 roles with one clip each and 1..64 contacts".into());
    }
    validate_take(roles, clips)
}

pub(crate) fn validate_take(roles: &[Role], clips: &[Bclip]) -> Result<(), String> {
    if roles.len() != clips.len() || !(1..=16).contains(&roles.len()) {
        return Err("expected 1..16 roles with one clip each".into());
    }
    let first = &clips[0].header;
    let mut seen = BTreeSet::new();
    for (r, c) in roles.iter().zip(clips) {
        let h = &c.header;
        if r.role.trim().is_empty()
            || r.role.len() > 128
            || !seen.insert(&r.role)
            || !(0.1..=10.).contains(&r.scale)
            || !(0.0..=10.).contains(&r.max_root_m)
            || !(0.0..=2.).contains(&r.max_hand_m)
            || r.pivot_m.iter().any(|x| !(-1000.0..=1000.).contains(x))
            || (r.support == Support::Fixed && r.max_root_m != 0.)
        {
            return Err(format!(
                "invalid or duplicate role, pivot, support or movement limit for {}",
                r.role
            ));
        }
        if h.fps == 0
            || !(2..=crate::bclip::MAX_BCLIP_FRAMES).contains(&h.frame_count)
            || (h.fps, h.frame_count, h.duration_ms)
                != (first.fps, first.frame_count, first.duration_ms)
            || ((h.frame_count - 1) as f64 * 1000. / f64::from(h.fps) - f64::from(h.duration_ms))
                .abs()
                > 1.
        {
            return Err(format!("inconsistent sample clock for {}", r.role));
        }
        if h.flags.contains(BclipFlags::ADDITIVE)
            || h.flags.contains(BclipFlags::TPOSE_REFERENCE)
            || h.flags.contains(BclipFlags::HAS_ROOT_MOTION)
            || c.root_motion.is_some()
        {
            return Err(format!(
                "{} needs an absolute, rest-basis clip with baked root motion",
                r.role
            ));
        }
        let mut ids = BTreeSet::new();
        for track in &c.tracks {
            if track.translations.as_ref().is_some_and(|v| {
                v.len() != h.frame_count as usize
                    || v.iter()
                        .flatten()
                        .any(|x| !x.is_finite() || x.abs() > 1000.)
            }) || track.rotations.as_ref().is_some_and(|v| {
                v.len() != h.frame_count as usize
                    || v.iter().any(|q| {
                        !(0.99..=1.01).contains(&glam::Quat::from_array(*q).length_squared())
                    })
            }) || (track.translations.is_none() && track.rotations.is_none())
            {
                return Err(format!("invalid track in {}", r.role));
            }
            if !ids.insert(track.bone_id) {
                return Err(format!("duplicate track in {}", r.role));
            }
        }
        if !ids.contains(&SKEL_PELVIS) {
            return Err(format!("missing pelvis in {}", r.role));
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Point {
    actor: usize,
    bone: u16,
}

// Store an endpoint once so the same hand cannot receive competing targets.
fn graph(
    roles: &[Role],
    clips: &[Bclip],
    contacts: &[Contact],
) -> Result<(Vec<Point>, Vec<Edge>), String> {
    let mut points = Vec::<Point>::new();
    let mut endpoint = |a: &Anchor| -> Result<usize, String> {
        let actor = roles
            .iter()
            .position(|r| r.role == a.role)
            .ok_or_else(|| format!("unknown role {}", a.role))?;
        let bone = bone_name_to_id(&a.bone)
            .filter(|b| bone_parent_id(*b).is_some())
            .ok_or_else(|| format!("unknown body joint {}", a.bone))?;
        let present = |id| clips[actor].tracks.iter().any(|t| t.bone_id == id);
        if !present(bone)
            || (roles[actor].max_hand_m > 0.
                && arm(bone).is_some_and(|(u, m)| !present(u) || !present(m)))
        {
            return Err(format!(
                "{} lacks the requested {} track or arm chain",
                a.role, a.bone
            ));
        }
        if let Some(i) = points
            .iter()
            .position(|p| p.actor == actor && p.bone == bone)
        {
            return Ok(i);
        }
        points.push(Point { actor, bone });
        Ok(points.len() - 1)
    };
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    for c in contacts {
        let a = endpoint(&c.a)?;
        let b = endpoint(&c.b)?;
        if c.a.role == c.b.role
            || !(0.0001..=10000.).contains(&c.weight)
            || !seen.insert((a.min(b), a.max(b)))
        {
            return Err(
                "expected unique contacts between different roles with positive weights".into(),
            );
        }
        edges.push(Edge {
            a,
            b,
            weight: c.weight,
            drift: Vec3::ZERO,
        });
    }
    Ok((points, edges))
}

// For each drift d and proposed relative translation v, require
// |d + s*v|^2 <= |d|^2 for every tick. Use a common factor per connected
// component so the rollback itself cannot change the solution direction.
fn protect_roots(
    roots: &mut [Vec3],
    points: &[Point],
    edges: &[Edge],
    samples: &[(Vec<Pose>, Vec<Vec3>)],
) -> usize {
    let mut factors = vec![1f32; roots.len()];
    for e in edges {
        let (a, b) = (points[e.a].actor, points[e.b].actor);
        let v = (roots[a] - roots[b]).as_dvec3();
        let length2 = v.length_squared();
        if length2 == 0. {
            continue;
        }
        for (_, changes) in samples {
            let d = (changes[e.a] - changes[e.b]).as_dvec3();
            let bound = (-2. * d.dot(v) / length2).max(0.) as f32;
            if bound <= 1. {
                factors[a] = factors[a].min(bound * (1. - 8. * f32::EPSILON));
            }
        }
    }
    for _ in 0..roots.len() {
        for e in edges {
            let (a, b) = (points[e.a].actor, points[e.b].actor);
            let f = factors[a].min(factors[b]);
            factors[a] = f;
            factors[b] = f;
        }
    }
    let mut limited = 0;
    for (r, f) in roots.iter_mut().zip(factors) {
        limited += usize::from(*r != Vec3::ZERO && f < 1.);
        *r *= f;
    }
    limited
}

// Rolling back one arm may expose another conflict at a shared anchor.
// Recheck until stable. Elbow and hand always belong to the same proposal.
fn protect_hands(edges: &[Edge], applied: &mut [Vec3], owners: &mut [Option<usize>]) {
    loop {
        let mut remove = BTreeSet::new();
        for e in edges {
            let corrected = e.drift + (applied[e.a] - applied[e.b]);
            if corrected.length_squared() > e.drift.length_squared() {
                remove.extend([owners[e.a], owners[e.b]].into_iter().flatten());
            }
        }
        if remove.is_empty() {
            break;
        }
        for (delta, owner) in applied.iter_mut().zip(owners.iter_mut()) {
            if owner.is_some_and(|id| remove.contains(&id)) {
                *delta = Vec3::ZERO;
                *owner = None;
            }
        }
    }
}

/// Plan one synchronized take in a shared Z-up frame. Input must be decoded,
/// non-additive clips. No game objects are changed and no offsets are accumulated.
pub fn align_motion(
    roles: &[Role],
    clips: &[Bclip],
    contacts: &[Contact],
) -> Result<AlignmentPlan, String> {
    validate(roles, clips, contacts)?;
    let (points, mut edges) = graph(roles, clips, contacts)?;
    let frames = clips[0].header.frame_count;
    let mut root_edges: Vec<_> = edges
        .iter()
        .map(|e| Edge {
            a: points[e.a].actor,
            b: points[e.b].actor,
            ..*e
        })
        .collect();
    let mut samples = Vec::with_capacity(frames as usize);
    for tick in 0..frames {
        let poses: Vec<_> = clips.iter().map(|c| sample(c, tick)).collect();
        let changes: Vec<_> = points
            .iter()
            .map(|p| {
                let role = &roles[p.actor];
                (poses[p.actor][&p.bone] - Vec3::from_array(role.pivot_m)) * (role.scale - 1.)
            })
            .collect();
        for (edge, root) in edges.iter().zip(&mut root_edges) {
            root.drift += (changes[edge.a] - changes[edge.b]) / frames as f32;
        }
        samples.push((poses, changes));
    }
    let limits: Vec<_> = roles
        .iter()
        .map(|r| Limit(r.support, r.max_root_m))
        .collect();
    let mut roots = offsets(&limits, &root_edges);
    let limited_root_count = protect_roots(&mut roots, &points, &edges, &samples);
    let hand_limits: Vec<_> = points
        .iter()
        .map(|p| {
            if arm(p.bone).is_some() {
                Limit(Support::Free, roles[p.actor].max_hand_m)
            } else {
                Limit(Support::Fixed, 0.)
            }
        })
        .collect();
    let mut plan = AlignmentPlan {
        fps: clips[0].header.fps,
        root_offsets_m: roles
            .iter()
            .zip(&roots)
            .map(|(r, v)| (r.role.clone(), v.to_array()))
            .collect(),
        frames: Vec::with_capacity(frames as usize),
        peak_before_mm: 0.,
        peak_after_mm: 0.,
        rms_before_mm: 0.,
        rms_after_mm: 0.,
        worse_samples: 0,
        limited_root_count,
        rejected_hand_targets: 0,
    };
    for (tick, (poses, changes)) in samples.into_iter().enumerate() {
        let mut frame = Frame {
            tick: tick as u32,
            hands: vec![],
            before_mm: vec![],
            after_mm: vec![],
        };
        for (e, r) in edges.iter_mut().zip(&root_edges) {
            let before = changes[e.a] - changes[e.b];
            frame.before_mm.push(before.length() * 1000.);
            e.drift = before + (roots[r.a] - roots[r.b]);
        }
        let mut applied = vec![Vec3::ZERO; points.len()];
        let mut owners = vec![None; points.len()];
        let mut pending = Vec::new();
        for (i, want) in offsets(&hand_limits, &edges).into_iter().enumerate() {
            if want.length_squared() <= 1e-14 {
                continue;
            }
            let Point { actor, bone } = points[i];
            let Some((upper, mid)) = arm(bone) else {
                continue;
            };
            let role = &roles[actor];
            let pivot = Vec3::from_array(role.pivot_m);
            let pos = |id| pivot + (poses[actor][&id] - pivot) * role.scale + roots[actor];
            let (shoulder, elbow, hand) = (pos(upper), pos(mid), pos(bone));
            let (u, l) = (shoulder.distance(elbow), elbow.distance(hand));
            if u.min(l) <= 1e-4 {
                return Err(format!("degenerate arm chain for {}", role.role));
            }
            let solve = solve_two_bone_ik(shoulder, hand + want, elbow, u, l);
            let delta = Vec3::from_array(solve.end_effector) - hand;
            // A reach clamp must never turn a small request into a bigger
            // movement or silently move a locked hand.
            if solve.pole_flip_detected || delta.length() > role.max_hand_m + 1e-6 {
                plan.rejected_hand_targets += 1;
                continue;
            }
            applied[i] = delta;
            owners[i] = Some(i);
            if let Some(j) = points
                .iter()
                .position(|p| p.actor == actor && p.bone == mid)
            {
                owners[j] = Some(i);
                applied[j] = Vec3::from_array(solve.mid_joint) - elbow;
            }
            pending.push((
                i,
                HandTarget {
                    role: role.role.clone(),
                    bone: bone_id_to_name(bone).unwrap().into(),
                    elbow_m: solve.mid_joint,
                    hand_m: solve.end_effector,
                    adjustment_mm: delta.length() * 1000.,
                },
            ));
        }
        protect_hands(&edges, &mut applied, &mut owners);
        for (i, target) in pending {
            if owners[i].is_some() {
                frame.hands.push(target);
            } else {
                plan.rejected_hand_targets += 1;
            }
        }
        for (e, before) in edges.iter().zip(&frame.before_mm) {
            let after = (e.drift + (applied[e.a] - applied[e.b])).length() * 1000.;
            frame.after_mm.push(after);
            plan.peak_before_mm = plan.peak_before_mm.max(*before);
            plan.peak_after_mm = plan.peak_after_mm.max(after);
            plan.rms_before_mm += before * before;
            plan.rms_after_mm += after * after;
            plan.worse_samples += usize::from(after > *before + 1e-4);
        }
        plan.frames.push(frame);
    }
    let n = (plan.frames.len() * contacts.len()) as f32;
    plan.rms_before_mm = (plan.rms_before_mm / n).sqrt();
    plan.rms_after_mm = (plan.rms_after_mm / n).sqrt();
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bclip::{BclipHeader, BclipTrack, BCLIP_VERSION};

    fn role(name: &str, scale: f32, support: Support, max_root_m: f32) -> Role {
        Role {
            role: name.into(),
            scale,
            pivot_m: [0.; 3],
            support,
            max_root_m,
            max_hand_m: 0.,
        }
    }

    fn clip(x: f32) -> Bclip {
        let track = |bone_id, p| BclipTrack {
            bone_id,
            translations: Some(vec![p; 2]),
            rotations: None,
        };
        let tracks = vec![
            track(SKEL_PELVIS, [x, 0., 0.]),
            track(SKEL_L_UPPER_ARM, [0.1, 0., 0.]),
            track(SKEL_L_FOREARM, [0.2, 0.1, 0.]),
            track(SKEL_L_HAND, [0.2, -0.1, 0.]),
        ];
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: tracks.len() as u16,
                frame_count: 2,
                marker_count: 0,
                reserved: 950,
                duration_ms: 33,
                clip_id_hash: 1,
            },
            tracks,
            root_motion: None,
            markers: vec![],
        }
    }

    fn contact(a: &str, bone: &str, b: &str) -> Contact {
        Contact {
            a: Anchor {
                role: a.into(),
                bone: bone.into(),
            },
            b: Anchor {
                role: b.into(),
                bone: "SKEL_Pelvis".into(),
            },
            weight: 1.,
        }
    }

    #[test]
    fn identity_preserves_the_authored_gap_without_corrections() {
        let mut a = role("a", 1., Support::Free, 0.2);
        a.max_hand_m = 0.15;
        let roles = [a, role("b", 1., Support::Floor, 0.2)];
        let p = align_motion(
            &roles,
            &[clip(0.1), clip(1.)],
            &[contact("a", "SKEL_L_Hand", "b")],
        )
        .unwrap();
        assert_eq!(p.peak_after_mm, 0.);
        assert_eq!(p.frames.len(), 2);
        assert!(p.frames.iter().all(|f| f.hands.is_empty()));
        assert!(p.root_offsets_m.values().all(|v| *v == [0.; 3]));
    }

    #[test]
    fn floor_limits_horizontal_motion_and_does_not_lift_or_move_the_fixed_actor() {
        let mut roles = [
            role("a", 1.1, Support::Floor, 0.06),
            role("b", 1., Support::Fixed, 0.),
        ];
        let clips = [clip(1.), clip(0.25)];
        let contacts = [contact("a", "SKEL_Pelvis", "b")];
        let p = align_motion(&roles, &clips, &contacts).unwrap();
        assert_eq!(p.root_offsets_m["b"], [0.; 3]);
        let offset = p.root_offsets_m["a"];
        assert!((offset[0] + 0.06).abs() < 1e-6);
        assert_eq!(offset[2], 0.);
        assert!(p.peak_after_mm > 90. && p.peak_after_mm < p.peak_before_mm);
        roles[0].support = Support::Free;
        roles[0].max_root_m = 0.2;
        let free = align_motion(&roles, &clips, &contacts).unwrap();
        assert!(free.peak_after_mm < 0.001);
        assert!(free.root_offsets_m["a"][2] < -0.09);
    }

    #[test]
    fn opposing_frames_do_not_trade_error_or_disable_an_unrelated_pair() {
        let roles = [
            role("a", 1.1, Support::Floor, 0.2),
            role("b", 1., Support::Fixed, 0.),
            role("c", 1.1, Support::Floor, 0.2),
            role("d", 1., Support::Fixed, 0.),
        ];
        let mut clips = [clip(1.), clip(0.), clip(1.), clip(0.)];
        clips[0].tracks[0].translations.as_mut().unwrap()[1][0] = -0.25;
        let p = align_motion(
            &roles,
            &clips,
            &[
                contact("a", "SKEL_Pelvis", "b"),
                contact("c", "SKEL_Pelvis", "d"),
            ],
        )
        .unwrap();
        assert_eq!(p.limited_root_count, 1);
        assert_eq!(p.root_offsets_m["a"], [0.; 3]);
        assert!(p.root_offsets_m["c"][0] < -0.09);
        assert_eq!(p.worse_samples, 0);
    }

    #[test]
    fn shared_hand_has_one_reachable_target_with_a_hard_budget() {
        let mut a = role("a", 1.1, Support::Fixed, 0.);
        a.max_hand_m = 0.03;
        let roles = [
            a,
            role("b", 1., Support::Fixed, 0.),
            role("c", 1., Support::Fixed, 0.),
        ];
        let contacts = [
            contact("a", "SKEL_L_Hand", "b"),
            contact("a", "SKEL_L_Hand", "c"),
        ];
        let p = align_motion(&roles, &[clip(0.1), clip(0.3), clip(0.6)], &contacts).unwrap();
        assert_eq!(p.worse_samples, 0);
        assert!(p.rms_after_mm < p.rms_before_mm);
        for f in p.frames {
            assert_eq!(f.hands.len(), 1);
            let h = &f.hands[0];
            assert!(h.adjustment_mm <= 30.001);
            let forearm = Vec3::from_array(h.hand_m).distance(Vec3::from_array(h.elbow_m));
            assert!((forearm - 1.1 * 0.05f32.sqrt()).abs() < 1e-4);
        }
    }

    #[test]
    fn one_conflict_retracts_both_joints_and_rechecks_the_other_contacts() {
        let edge = |a, b| Edge {
            a,
            b,
            weight: 1.,
            drift: Vec3::X,
        };
        let mut owners = [Some(0), Some(0), Some(2), None, Some(4)];
        let mut applied = [-Vec3::X, Vec3::X, Vec3::X, Vec3::ZERO, -Vec3::X];
        protect_hands(
            &[edge(2, 1), edge(1, 3), edge(4, 3)],
            &mut applied,
            &mut owners,
        );
        assert_eq!(owners, [None, None, None, None, Some(4)]);
        assert_eq!(applied[0..4], [Vec3::ZERO; 4]);
        assert_eq!(applied[4], -Vec3::X);
    }

    #[test]
    fn rejects_bad_clocks_missing_chains_and_invalid_samples() {
        let mut roles = [
            role("a", 1.1, Support::Fixed, 0.),
            role("b", 1., Support::Floor, 0.05),
        ];
        roles[0].max_hand_m = 0.1;
        let contacts = [contact("a", "SKEL_L_Hand", "b")];
        let mut clips = [clip(0.2), clip(0.)];
        let check = |clips: &[Bclip]| assert!(align_motion(&roles, clips, &contacts).is_err());
        clips[1].header.fps = 60;
        check(&clips);
        clips[1] = clip(0.);
        clips[1].header.flags = BclipFlags::ADDITIVE;
        check(&clips);
        clips[1] = clip(0.);
        clips[0].tracks.remove(2);
        check(&clips);
        clips[0] = clip(0.);
        clips[0].tracks[0].translations.as_mut().unwrap().pop();
        check(&clips);
        clips[0] = clip(0.);
        clips[0].tracks[0].translations.as_mut().unwrap()[0][1] = f32::NAN;
        check(&clips);
    }

    #[test]
    fn rejects_duplicate_anchors_bad_weights_and_role_ambiguity() {
        let mut roles = [
            role("a", 1.1, Support::Fixed, 0.),
            role("b", 1., Support::Floor, 0.05),
        ];
        let clips = [clip(1.), clip(0.)];
        let mut c = contact("a", "SKEL_Pelvis", "b");
        assert!(align_motion(
            &roles,
            &clips,
            &[
                contact("a", "SKEL_Pelvis", "b"),
                contact("b", "SKEL_Pelvis", "a")
            ]
        )
        .is_err());
        c.weight = f32::INFINITY;
        assert!(align_motion(&roles, &clips, std::slice::from_ref(&c)).is_err());
        c.weight = 1.;
        roles[1].role = "a".into();
        assert!(align_motion(&roles, &clips, &[c]).is_err());
    }
}
