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
    spine: [Joint; 4],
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
        let pelvis = Joint {
            source: t + Vec3::Z * (height as f32 * 0.001),
            native,
            rotation,
        };
        let mut rig = Self {
            rest: default_biped_rest_positions(metrics),
            localized: height == 0,
            chest: pelvis,
            spine: [pelvis; 4],
        };
        for (i, &id) in SPINE[1..].iter().enumerate() {
            rig.spine[i] = rig.chest;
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

/// After entry interpolation, lift only by the depth of the lowest sole.
/// Keep both leg chains, relative swing height and the authored XY unchanged.
pub(crate) fn clear_floor(poses: &mut [BonePoseOverride], metrics: SkeletonMetrics) {
    let Some((t, rotation)) = pose(poses, SKEL_PELVIS) else {
        return;
    };
    let Some(rig) = Rig::new(metrics, Vec3::ZERO, 0, poses) else {
        return;
    };
    let rest = rig.rest;
    let position = |id| rest.iter().find(|p| p.0 == id).map(|p| p.1);
    let heel = metrics.heel_offset_mm as f32 / 1000.0;
    // Standing labels can also occur on kneeling or prone imports. Fade
    // out at the vertical cosine and leg ratios used by grounding.rs.
    let pelvis = rig.spine[0].native;
    let up = (rig.chest.native - pelvis).normalize_or_zero().z;
    let lower = metrics.lower_leg_mm as f32 * 0.001;
    let leg = lower + metrics.upper_leg_mm as f32 * 0.001;
    let mut support = smootherstep01((up - 0.45) / 0.25)
        * smootherstep01((pelvis.z / leg - 0.72) / 0.18);
    let mut lift = 0.0_f32;
    for chain in [
        [SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT],
        [SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT],
    ] {
        let mut p = pelvis;
        let mut q = rotation;
        let mut parent = SKEL_PELVIS;
        for id in chain {
            let Some(local) = poses
                .iter()
                .find(|o| o.bone_id == id)
                .and_then(|o| o.local_rotation)
                .map(Quat::from_array)
                .filter(|q| q.is_normalized())
            else {
                return;
            };
            let (Some(child), Some(base)) = (position(id), position(parent)) else {
                return;
            };
            // T-pose leg offsets point down before native rest-basis conversion.
            let offset = if parent == SKEL_PELVIS {
                child - base
            } else {
                Vec3::NEG_Z * child.distance(base)
            };
            p += q * offset;
            if matches!(id, SKEL_L_CALF | SKEL_R_CALF) {
                support = support.min(smootherstep01((p.z / lower - 0.30) / 0.20));
            }
            q = (q * local).normalize();
            parent = id;
        }
        let sole = crate::body_proxy::foot_capsule(p, q, heel);
        lift = lift.max(sole.radius - sole.start[2].min(sole.end[2]));
    }
    // A foot capsule spans 18 cm. Release corrections between half and
    // one footprint of penetration and before either relative-Z boundary.
    let depth = smootherstep01((0.18 - lift) / 0.09);
    let z_room = (t.z + 1.20).min(0.45 - t.z - lift);
    let correction = lift * support * depth * smootherstep01(z_room / 0.09);
    if correction > 0.0 {
        if let Some(p) = poses.iter_mut().find(|o| o.bone_id == SKEL_PELVIS) {
            p.local_translation = Some((t + Vec3::Z * correction).to_array());
        }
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
    // Freeze the source residuals before changing either shoulder.
    // A one-shot starts with the partner's arms still sweeping into the
    // take. Delay forward weight transfer until the hands have settled.
    // Loop clocks wrap, so they must never restart an entry ramp.
    let recruitment = if looping {
        1.0
    } else {
        smootherstep01((time - 0.25) / 0.65)
    };
    let arms = ARMS.map(|ids| Reach::plan(poses, &rig, ids, head, recruitment));
    let shift = assist_spine(poses, &rig, &arms);
    let goals = arms.map(|arm| arm?.fit(poses, &rig, shift, &skull, radius));
    Some(EntryGuard {
        goals,
        toward: (partner.origin - actor.origin).normalize_or_zero(),
        metrics: actor.metrics,
        origin: actor.origin,
    })
}

#[derive(Clone, Copy)]
struct Reach {
    ids: [u16; 4],
    joints: [Joint; 4],
    target: Vec3,
    weight: f32,
    lean: [Vec3; 2],
    shrug: Vec3,
}

// Two spine segments share the load. Restore chest orientation at the top
// so the correction doesn't introduce roll in the head or the other arm.
fn assist_spine(poses: &mut [BonePoseOverride], rig: &Rig, arms: &[Option<Reach>; 2]) -> Vec3 {
    let mut lean = [Vec3::ZERO; 2];
    for arm in arms.iter().flatten() {
        lean[0] += arm.lean[0];
        lean[1] += arm.lean[1];
    }
    if lean == [Vec3::ZERO; 2] {
        return Vec3::ZERO;
    }
    let [pelvis, lower, mid, upper] = rig.spine;
    let a = Quat::from_scaled_axis(lean[0].clamp_length_max(0.14));
    let b = Quat::from_scaled_axis(lean[1].clamp_length_max(0.12)) * a;
    for (id, local) in [
        (
            SKEL_SPINE0,
            pelvis.rotation.conjugate() * a * lower.rotation,
        ),
        (
            SKEL_SPINE1,
            (a * lower.rotation).conjugate() * b * mid.rotation,
        ),
        (
            SKEL_SPINE3,
            (b * upper.rotation).conjugate() * rig.chest.rotation,
        ),
    ] {
        // Rig construction requires all three tracks.
        if let Some(p) = poses.iter_mut().find(|p| p.bone_id == id) {
            p.local_rotation = Some(local.normalize().to_array());
        }
    }
    lower.native + a * (mid.native - lower.native) + b * (rig.chest.native - mid.native)
        - rig.chest.native
}

impl Reach {
    fn plan(
        poses: &[BonePoseOverride],
        rig: &Rig,
        ids: [u16; 4],
        head: Joint,
        recruitment: f32,
    ) -> Option<Self> {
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

        let goal = head.native + residual;
        let reach = shoulder.native.distance(elbow.native) + elbow.native.distance(wrist.native);
        let delta = goal - shoulder.native;
        let direction = delta.try_normalize()?;
        // Stay near the soft extension region without driving a straight elbow.
        let deficit = (delta.length() - 0.97 * reach).max(0.0);
        let demand = recruitment * weight * smootherstep01(deficit / 0.025) * deficit.min(0.12);
        // Damped least squares along the reach direction. The clavicle is more
        // mobile than the lumbar spine, so let it contribute with a higher gain.
        // Chest counter-rotation leaves only the offset up to the chest
        // available as a spine lever. The clavicle rotates the upper-arm root.
        let j0 = (rig.chest.native - rig.spine[1].native).cross(direction);
        let j1 = (rig.chest.native - rig.spine[2].native).cross(direction);
        let jc = (shoulder.native - base.native).cross(direction);
        let scale = demand
            / (j0.length_squared() + j1.length_squared() + 6.0 * jc.length_squared() + 0.0025);
        let lean = [j0 * scale, j1 * scale];
        let shrug = (jc * (6.0 * scale)).clamp_length_max(0.40);
        let target = wrist.native + (goal - wrist.native).clamp_length_max(0.30 + 2.0 * demand);
        Some(Self {
            ids,
            joints: [base, shoulder, elbow, wrist],
            target,
            weight,
            lean,
            shrug,
        })
    }

    fn fit(
        self,
        poses: &mut [BonePoseOverride],
        rig: &Rig,
        shift: Vec3,
        skull: &OrientedCapsule,
        radius: f32,
    ) -> Option<(Vec3, f32)> {
        let Self {
            ids,
            joints: [mut base, mut shoulder, mut elbow, mut wrist],
            target,
            weight,
            shrug,
            ..
        } = self;
        let [clavicle, upper, lower, hand] = ids;
        if shrug != Vec3::ZERO {
            let rotation = Quat::from_scaled_axis(shrug);
            let local = shoulder.native - base.native;
            let movement = rotation * local - local;
            base.rotation = (rotation * base.rotation).normalize();
            poses
                .iter_mut()
                .find(|p| p.bone_id == clavicle)?
                .local_rotation = Some(
                (rig.chest.rotation.conjugate() * base.rotation)
                    .normalize()
                    .to_array(),
            );
            shoulder.native += movement;
            elbow.native += movement;
            wrist.native += movement;
        }
        for joint in [&mut base, &mut shoulder, &mut elbow, &mut wrist] {
            joint.native += shift;
        }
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

pub(crate) fn may_drive_arm(side: usize, name: &str) -> bool {
    // A semantic socket can be rebound by an actor profile at playback. Its
    // ownership cannot be proved at manifest validation, so fail closed.
    let Some(id) = bone_name_to_id(name) else { return true };
    drives_arm(side, id)
}

pub(crate) fn drives_arm(side: usize, mut id: u16) -> bool {
    loop {
        if ARMS[side].contains(&id) {
            return true;
        }
        let Some(parent) = extended_bone_parent_id(id) else { return false };
        id = parent;
    }
}

pub(crate) fn invalid_track(clip: &Bclip, side: usize) -> Option<u16> {
    SPINE.into_iter().chain(ARMS[side]).find(|&id| {
        let mut tracks = clip.tracks.iter().filter(|t| t.bone_id == id);
        !tracks.next().and_then(|t| t.rotations.as_ref()).is_some_and(|qs| {
            qs.len() == clip.header.frame_count as usize && tracks.next().is_none()
        })
    })
}

#[derive(Clone, Copy)]
pub(crate) struct HandFrame {
    pub metrics: SkeletonMetrics,
    pub origin: Vec3,
    pub heading: Quat,
    pub side: usize,
    pub offset: Vec3,
}

impl HandFrame {
    fn chain(self, poses: &[BonePoseOverride]) -> Option<[Joint; 4]> {
        let ids = ARMS[self.side];
        for id in SPINE.into_iter().chain(ids) {
            let mut matches = poses.iter().filter(|p| p.bone_id == id);
            if !Quat::from_array(matches.next()?.local_rotation?).is_normalized()
                || matches.next().is_some()
            {
                return None;
            }
        }
        let rig = Rig::new(self.metrics, Vec3::ZERO, 0, poses)?;
        let base = rig.child(poses, rig.chest, ids[0])?;
        let shoulder = rig.child(poses, base, ids[1])?;
        let elbow = rig.child(poses, shoulder, ids[2])?;
        let wrist = rig.child(poses, elbow, ids[3])?;
        Some([base, shoulder, elbow, wrist])
    }

    fn marker(self, wrist: Joint) -> Vec3 {
        self.origin + self.heading * (wrist.native + wrist.rotation * self.offset)
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum FitStatus {
    LayerUnavailable,
    InvalidPose,
    SolveFailed,
    Applied {
        initial_gap_mm: f32,
        residual_mm: f32,
        actual_mm: [f32; 2],
        reach_limited: [bool; 2],
        capped: bool,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FitSample {
    pub time: f32,
    pub status: FitStatus,
}

/// Both localized poses share one rigid placement transform. Work in the original
/// pair frame so placement cancels, and freeze both markers before solving either arm.
pub(crate) fn fit_hands(
    hands: &crate::manifest::PairedHandsSpec,
    time: f32,
    [a, b]: [HandFrame; 2],
    left: &mut [BonePoseOverride],
    right: &mut [BonePoseOverride],
    status: &mut FitStatus,
) -> Option<f32> {
    let outside = (hands.from_sec - time).max(time - hands.to_sec);
    if !time.is_finite() || time <= 0.0 || outside >= hands.blend_sec {
        return None;
    }
    let weight = smootherstep01(1.0 - outside.max(0.0) / hands.blend_sec);
    *status = FitStatus::InvalidPose;
    let ca = a.chain(left)?;
    let cb = b.chain(right)?;
    let delta = (b.marker(cb[3]) - a.marker(ca[3])) * 0.5;
    let distance = delta.length();
    if !distance.is_finite() {
        return None;
    }
    // An exact match still owns the contact through this frame's additive pass.
    if distance < 1e-7 {
        *status = FitStatus::Applied {
            initial_gap_mm: distance * 2000.0,
            residual_mm: distance * 2000.0,
            actual_mm: [0.0; 2],
            reach_limited: [false; 2],
            capped: false,
        };
        return Some(weight);
    }
    *status = FitStatus::SolveFailed;
    // Round the final tenth of the travel limit with a C1 quadratic shoulder.
    let cap = hands.max_correction_m;
    let w = cap * 0.1;
    let travel = if distance < cap - w {
        distance
    } else {
        cap - (cap + w - distance).max(0.0).powi(2) / (4.0 * w)
    };
    let step = delta * (travel / distance);
    let solve = |frame: HandFrame, chain: [Joint; 4], shift: Vec3, poses: &[BonePoseOverride]| {
        let ids = ARMS[frame.side];
        let mut indices = [0; 4];
        for (index, id) in indices.iter_mut().zip(ids) {
            *index = poses.iter().position(|p| p.bone_id == id)?;
        }
        let mut scratch = indices.map(|i| poses[i]);
        // The wrist orientation stays fixed, so marker and wrist displacements coincide.
        let target = chain[3].native + frame.heading.conjugate() * shift;
        // Soft reach can retract an already straight arm even for a tiny goal.
        // Ease the rotations themselves and bound the actual FK displacement.
        let limit = cap.min(distance) * weight;
        let mut strength = weight;
        for _ in 0..12 {
            let (end, limited) = solve_arm(&mut scratch, ids, chain, target, strength, None)?;
            let moved = end.distance(chain[3].native);
            if moved <= limit + 1e-6 {
                return Some((indices, scratch, frame.heading * (end - chain[3].native), limited));
            }
            strength *= (limit / moved).min(0.98);
        }
        None
    };
    let (ia, pa, da, la) = solve(a, ca, step, left)?;
    let (ib, pb, db, lb) = solve(b, cb, -step, right)?;
    *status = FitStatus::Applied {
        initial_gap_mm: distance * 2000.0,
        residual_mm: (delta * 2.0 + db - da).length() * 1000.0,
        actual_mm: [da.length() * 1000.0, db.length() * 1000.0],
        reach_limited: [la, lb],
        capped: distance > cap - w,
    };
    for i in 1..4 {
        left[ia[i]] = pa[i];
        right[ib[i]] = pb[i];
    }
    Some(weight)
}

/// Yield only generated breath and sway on ancestors of the fitted hand. Keep
/// identity samples at full contact so the previous frame cannot linger.
pub(crate) fn yield_automatic_motion(
    side: Option<usize>,
    contact: f32,
    deltas: &mut [BonePoseOverride],
) {
    let Some(side) = side.filter(|_| contact > 0.0) else { return };
    for delta in deltas {
        if !SPINE[1..].contains(&delta.bone_id) && delta.bone_id != ARMS[side][0] {
            continue;
        }
        let keep = 1.0 - contact;
        if let Some(v) = &mut delta.local_translation {
            *v = (Vec3::from_array(*v) * keep).to_array();
        }
        if let Some(q) = &mut delta.local_rotation {
            *q = Quat::IDENTITY.slerp(Quat::from_array(*q), keep).to_array();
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
) -> Option<(Vec3, bool)> {
    let mut limited = false;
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
        limited = solved.hyperextension_clamped || solved.error_mm > 0.001;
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
    Some((root + u * (shoulder.rotation.conjugate() * a) + f * (elbow.rotation.conjugate() * b), limited))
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

    #[test]
    fn paired_hands_fit_rotated_mirrored_markers_atomically() {
        let hands = crate::manifest::PairedHandsSpec {
            role: "a".into(), bone: "SKEL_L_Hand".into(), offset_m: [0.1, 0.0, 0.0],
            other_role: "b".into(), other_bone: "SKEL_R_Hand".into(),
            other_offset_m: [-0.1, 0.0, 0.0],
            from_sec: 1.0, to_sec: 2.0, blend_sec: 0.5, max_correction_m: 0.08,
        };
        let clip = clip(Vec3::Z * 0.95);
        assert_eq!(invalid_track(&clip, 0), None);
        assert_eq!(invalid_track(&clip, 1), Some(SKEL_R_CLAVICLE));
        let mut p = clip.sample(0.0).bone_poses;
        let mut q = p.clone();
        for pose in &mut q {
            if let Some(i) = ARMS[0].iter().position(|id| *id == pose.bone_id) {
                pose.bone_id = ARMS[1][i];
            }
        }
        let a = HandFrame {
            metrics: SkeletonMetrics::preset_average(), origin: Vec3::ZERO,
            heading: Quat::from_rotation_z(0.6), side: 0, offset: Vec3::X * 0.1,
        };
        let mut b = HandFrame {
            heading: Quat::from_rotation_z(-0.4), side: 1, offset: -a.offset, ..a
        };
        let wa = a.chain(&p).unwrap()[3];
        let wb = b.chain(&q).unwrap()[3];
        b.origin = a.marker(wa) - b.marker(wb) + Vec3::Z * 0.06;
        let mut status = FitStatus::LayerUnavailable;
        let original = (p.clone(), q.clone());
        for (time, expected) in [(0.75, 0.5), (1.5, 1.0), (2.25, 0.5)] {
            assert_eq!(fit_hands(&hands, time, [a, a], &mut p, &mut original.0.clone(), &mut status), Some(expected));
            assert!(matches!(status, FitStatus::Applied { residual_mm: 0.0, capped: false, .. }));
            assert_eq!(p, original.0);
        }
        for time in [0.4, 2.6] {
            assert!(fit_hands(&hands, time, [a, b], &mut p, &mut q, &mut status).is_none());
            assert_eq!((&p, &q), (&original.0, &original.1));
        }
        fit_hands(&hands, 1.5, [a, b], &mut p, &mut q, &mut status).unwrap();
        let fa = a.chain(&p).unwrap()[3];
        let fb = b.chain(&q).unwrap()[3];
        assert!(a.marker(fa).distance(b.marker(fb)) < 1e-5);
        assert!(fa.rotation.dot(wa.rotation).abs() > 0.99999);
        assert!(fb.rotation.dot(wb.rotation).abs() > 0.99999);
        b.origin += Vec3::Z * 4.0;
        fit_hands(&hands, 1.5, [a, b], &mut p, &mut q, &mut status).unwrap();
        assert!((a.chain(&p).unwrap()[3].native.distance(fa.native) - 0.08).abs() < 1e-5);
        for pose in &mut p {
            if pose.bone_id == SKEL_L_FOREARM {
                pose.local_rotation = Some(Quat::IDENTITY.to_array());
            }
        }
        let straight = a.chain(&p).unwrap()[3];
        let tiny = crate::manifest::PairedHandsSpec { max_correction_m: 0.0001, ..hands.clone() };
        for time in [0.501, 1.5] {
            let mut trial = p.clone();
            fit_hands(&tiny, time, [a, b], &mut trial, &mut q.clone(), &mut status).unwrap();
            let FitStatus::Applied { capped, actual_mm, reach_limited, .. } = status else { panic!() };
            assert!(capped && actual_mm[0] <= 0.102 && reach_limited[0]);
            let moved = a.chain(&trial).unwrap()[3].native.distance(straight.native);
            assert!(moved <= if time < 1.0 { 0.000002 } else { 0.000102 });
        }
        let before = p.clone();
        q.retain(|pose| pose.bone_id != SKEL_R_HAND);
        assert!(fit_hands(&hands, 1.5, [a, b], &mut p, &mut q, &mut status).is_none());
        assert!(matches!(status, FitStatus::InvalidPose));
        assert_eq!(p, before);
    }

    #[test]
    fn paired_hands_yield_only_automatic_ancestors_without_stale_deltas() {
        let rotation = Quat::from_rotation_x(0.1);
        let input = [SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3, SKEL_R_CLAVICLE,
            SKEL_L_CLAVICLE, SKEL_NECK_1, SKEL_PELVIS].map(|id| {
            BonePoseOverride::new(id, Some(Vec3::Y.to_array()), Some(rotation.to_array()), 0.7)
        });
        for (side, weight) in [(None, 1.0), (Some(1), 0.0), (Some(1), 0.5), (Some(1), 1.0)] {
            let mut frame = input;
            yield_automatic_motion(side, weight, &mut frame);
            assert_eq!(&frame[4..], &input[4..]);
            let keep = if side.is_none() { 1.0 } else { 1.0 - weight };
            for delta in &frame[..4] {
                assert_eq!(delta.weight, 0.7);
                assert_eq!(delta.local_translation, Some((Vec3::Y * keep).to_array()));
                let actual = Quat::from_array(delta.local_rotation.unwrap());
                assert!(actual.abs_diff_eq(Quat::from_rotation_x(0.1 * keep), 1e-6));
            }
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
    fn tilted_toe_clears_floor_without_flattening_swing_or_destroying_xy() {
        let m = SkeletonMetrics::preset_average();
        let mut poses = [
            SKEL_PELVIS,
            SKEL_SPINE0,
            SKEL_SPINE1,
            SKEL_SPINE2,
            SKEL_SPINE3,
            SKEL_L_THIGH,
            SKEL_L_CALF,
            SKEL_L_FOOT,
            SKEL_R_THIGH,
            SKEL_R_CALF,
            SKEL_R_FOOT,
        ]
        .map(|id| {
            let q = match id {
                SKEL_L_FOOT => Quat::from_rotation_x(0.1),
                SKEL_R_THIGH => Quat::from_rotation_x(0.5),
                _ => Quat::IDENTITY,
            };
            BonePoseOverride::new(
                id,
                (id == SKEL_PELVIS).then_some([0.08, -0.02, 0.0]),
                Some(q.to_array()),
                1.0,
            )
        });
        let original = poses;
        clear_floor(&mut poses, m);
        let [x, y, z] = poses[0].local_translation.unwrap();
        assert_eq!([x, y], [0.08, -0.02]);
        assert!(z > 0.0);
        assert_eq!(poses[1..], original[1..]);
        let mut applied = poses;
        applied[0].local_translation.as_mut().unwrap()[2] += m.pelvis_height_mm as f32 / 1000.;
        crate::pose_eval::retarget_pre_expr_ik_overrides_to_default_biped(m, &mut applied);
        let bones = solve_fk_world_bones(TransformPod::IDENTITY, m, &applied);
        let ankle = bones.iter().find(|b| b.0 == SKEL_L_FOOT).unwrap().1;
        let sole = crate::body_proxy::foot_capsule(
            ankle.position_vec3(),
            ankle.rotation_quat(),
            m.heel_offset_mm as f32 / 1000.,
        );
        assert!((sole.end[2] - sole.radius).abs() < 1e-5);
        poses[0].local_translation.as_mut().unwrap()[2] = 0.1;
        let airborne = poses;
        clear_floor(&mut poses, m);
        assert_eq!(poses, airborne);
    }

    #[test]
    fn deep_or_nonstanding_poses_release_floor_correction_continuously() {
        let m = SkeletonMetrics::preset_average();
        let lift = |z: f32, bend: f32| {
            let mut poses = [
                SKEL_PELVIS,
                SKEL_SPINE0,
                SKEL_SPINE1,
                SKEL_SPINE2,
                SKEL_SPINE3,
                SKEL_L_THIGH,
                SKEL_L_CALF,
                SKEL_L_FOOT,
                SKEL_R_THIGH,
                SKEL_R_CALF,
                SKEL_R_FOOT,
            ]
            .map(|id| {
                let q = if id == SKEL_SPINE0 {
                    Quat::from_rotation_x(bend)
                } else {
                    Quat::IDENTITY
                };
                BonePoseOverride::new(
                    id,
                    (id == SKEL_PELVIS).then_some([0., 0., z]),
                    Some(q.to_array()),
                    1.0,
                )
            });
            clear_floor(&mut poses, m);
            poses[0].local_translation.unwrap()[2] - z
        };
        assert!(lift(-0.04, 0.) > 0.039);
        assert_eq!(lift(-0.04, std::f32::consts::FRAC_PI_2), 0.);
        assert_eq!(lift(-0.19, 0.), 0.);
        for z in [-1.20, -0.18, -0.09, 0.45] {
            assert!((lift(z - 0.0001, 0.) - lift(z + 0.0001, 0.)).abs() < 0.001);
        }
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
    fn unreachable_wrist_uses_bounded_lean_without_stretch_or_lower_body_motion() {
        let mut a = clip(Vec3::ZERO);
        let forearm = a
            .tracks
            .iter_mut()
            .find(|p| p.bone_id == SKEL_L_FOREARM)
            .unwrap();
        forearm.rotations = Some(vec![Quat::IDENTITY.to_array(); 2]);
        let b = clip(Vec3::new(0.84, 0., -0.19));
        let own = Actor {
            metrics: SkeletonMetrics::preset_5ft0(),
            ..actor(&a)
        };
        let other = Actor {
            metrics: SkeletonMetrics::preset_6ft5(),
            ..actor(&b)
        };
        let mut poses = a.sample(0.5).bone_poses;
        let original = poses.clone();
        let guard = fit(&mut poses, own, other, 1.0, false).unwrap();
        let replay = |mut samples: Vec<BonePoseOverride>| {
            for p in &mut samples {
                p.local_translation = None;
            }
            retarget_tpose_overrides_to_default_biped(own.metrics, &mut samples);
            solve_fk_world_bones(TransformPod::IDENTITY, own.metrics, &samples)
        };
        let start = replay(original);
        let end = replay(poses);
        let before = |id| start.iter().find(|p| p.0 == id).unwrap().1;
        let after = |id| end.iter().find(|p| p.0 == id).unwrap().1;
        let wrist = after(SKEL_L_HAND);
        // Authored wrist (.66,0,1.46) sits 18 cm inward from the partner's head.
        let goal = Vec3::new(0.66, 0., 1.62);
        let unreachable = before(SKEL_L_UPPER_ARM).position_vec3().distance(goal)
            - before(SKEL_L_UPPER_ARM)
                .position_vec3()
                .distance(before(SKEL_L_HAND).position_vec3());
        assert!(unreachable > 0.055);
        assert!(wrist.position_vec3().distance(goal) < unreachable - 0.025);
        assert!(wrist.position_vec3().distance(guard.goals[0].unwrap().0) < 1e-5);
        for id in [SKEL_PELVIS, SKEL_L_FOOT, SKEL_R_FOOT] {
            assert_eq!(before(id), after(id));
        }
        for (parent, child) in [
            (SKEL_L_UPPER_ARM, SKEL_L_FOREARM),
            (SKEL_L_FOREARM, SKEL_L_HAND),
        ] {
            let old = before(parent)
                .position_vec3()
                .distance(before(child).position_vec3());
            let new = after(parent)
                .position_vec3()
                .distance(after(child).position_vec3());
            assert!((old - new).abs() < 1e-5);
        }
        for id in [SKEL_SPINE3, SKEL_L_HAND] {
            assert!(
                before(id)
                    .rotation_quat()
                    .dot(after(id).rotation_quat())
                    .abs()
                    > 0.99999
            );
        }
        assert!(
            after(SKEL_L_CLAVICLE)
                .rotation_quat()
                .angle_between(before(SKEL_L_CLAVICLE).rotation_quat())
                <= 0.401
        );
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
        init.capture_shared_entry(
            &live, TransformPod::IDENTITY, skel,
            backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE,
            &target, 0.19,
        );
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
