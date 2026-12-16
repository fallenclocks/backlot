//! Rotation-only contact fitting in the original shared coordinate system.
//! Both pelvis headings and their initial XY offsets are still present here.
use crate::{
    bclip::{smootherstep01, Bclip},
    body_proxy::{build_actor_torso_ellipsoids, capsule_vs_capsule, capsule_vs_ellipsoid,
        effective_contact_rule_for_pair, OrientedCapsule, OrientedEllipsoid},
    ik::solve_two_bone_ik,
    rig_binding::{Binding, ARMS, LEGACY, SPINE},
    pose_eval::normalize_pelvis_translation,
};
use backlot_bridge::{bones::*, BonePoseOverride, SkeletonMetrics, TransformPod};
use glam::{Quat, Vec3};

#[derive(Clone, Copy)]
pub(crate) struct Actor<'a> {
    pub clip: &'a Bclip,
    pub metrics: SkeletonMetrics,
    pub origin: Vec3,
}

#[derive(Clone, Copy)]
struct Joint {
    source: Vec3,
    native: Vec3,
    rotation: Quat,
}

type Rig = BoundRig<'static, 22, 5>;

struct BoundRig<'a, const N: usize, const S: usize> {
    binding: &'a Binding<N, S>,
    rest: [(u16, Vec3); N],
    chest: Joint,
    spine: [Joint; S],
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
        Self::bind(&LEGACY, default_biped_rest_positions(metrics), metrics, origin, height, poses)
    }
}

impl<'a, const N: usize, const S: usize> BoundRig<'a, N, S> {
    fn bind(
        binding: &'a Binding<N, S>,
        rest: [(u16, Vec3); N],
        metrics: SkeletonMetrics,
        origin: Vec3,
        height: u16,
        poses: &[BonePoseOverride],
    ) -> Option<Self> {
        let spine = binding.ids(binding.spine);
        let (t, rotation) = pose(poses, spine[0])?;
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
            binding,
            rest,
            localized: height == 0,
            chest: pelvis,
            spine: [pelvis; S],
        };
        for (i, &id) in spine.iter().enumerate().skip(1) {
            rig.chest = rig.child(poses, rig.chest, id)?;
            rig.spine[i] = rig.chest;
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
        let idx = self.binding.index(id)?;
        let parent_idx = self.binding.parents[idx]?;
        let position = |index: usize| {
            let [id] = self.binding.ids([index]);
            let (actual, p) = self.rest[index];
            if actual == id {
                Some(p)
            } else {
                self.rest.iter().find(|p| p.0 == id).map(|p| p.1)
            }
        };
        let offset = position(idx)? - position(parent_idx)?;
        // The bridge changes the hanging arm basis to the canonical +/- X axis.
        let offset = if self.binding.arms[0][2..].contains(&idx) {
            Vec3::X * offset.length()
        } else if self.binding.arms[1][2..].contains(&idx) {
            Vec3::NEG_X * offset.length()
        } else {
            offset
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
    let [pelvis, lower, mid, upper, _] = rig.spine;
    let a = Quat::from_scaled_axis(lean[0].clamp_length_max(0.14));
    let b = Quat::from_scaled_axis(lean[1].clamp_length_max(0.12)) * a;
    for (id, local) in [
        (
            SPINE[1],
            pelvis.rotation.conjugate() * a * lower.rotation,
        ),
        (
            SPINE[2],
            (a * lower.rotation).conjugate() * b * mid.rotation,
        ),
        (
            SPINE[4],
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
    /// Use the partner's interpolated spine, including the current alignment
    /// command. Both arm corrections leave the spine unchanged.
    pub(crate) fn torso(
        poses: &[BonePoseOverride],
        metrics: SkeletonMetrics,
        root: TransformPod,
    ) -> Option<[OrientedEllipsoid; 3]> {
        let rig = Rig::new(metrics, Vec3::ZERO, 0, poses)?;
        let bones = std::array::from_fn::<_, 5, _>(|i| {
            let joint = rig.spine[i];
            let q = root.rotation_quat();
            (SPINE[i], TransformPod::from_glam(
                root.position_vec3() + q * joint.native,
                (q * joint.rotation).normalize(),
            ))
        });
        Some(build_actor_torso_ellipsoids(root, metrics, &bones))
    }

    pub(crate) fn clear_torso(
        poses: &mut [BonePoseOverride],
        metrics: SkeletonMetrics,
        root: TransformPod,
        torso: &[OrientedEllipsoid; 3],
        rules: &[crate::manifest::ContactRuleSpec],
        strengths: [f32; 2],
    ) {
        if strengths == [0.0; 2] { return }
        let Some(rig) = Rig::new(metrics, Vec3::ZERO, 0, poses) else { return };
        let Some(own) = Self::torso(poses, metrics, root) else { return };
        let q = root.rotation_quat();
        let radius = (metrics.effective_arm_radius_mm() as f32 * 0.001).max(0.020);
        for (side, ids) in ARMS.into_iter().enumerate() {
            let strength = strengths[side];
            if strength <= 0.0 { continue }
            let Some(base) = rig.child(poses, rig.chest, ids[0]) else { continue };
            let Some(shoulder) = rig.child(poses, base, ids[1]) else { continue };
            let Some(elbow) = rig.child(poses, shoulder, ids[2]) else { continue };
            let Some(wrist) = rig.child(poses, elbow, ids[3]) else { continue };
            let pivot = root.position_vec3() + q * shoulder.native;
            let e = q * (elbow.native - shoulder.native);
            let w = q * (wrist.native - shoulder.native);
            let parts = [["l_forearm", "l_hand"], ["r_forearm", "r_hand"]][side];
            let blocked = parts.map(|part| ["pelvis", "belly", "chest"].map(|other| {
                effective_contact_rule_for_pair(rules, part, other)
                    .is_none_or(|r| r.mode == crate::manifest::ContactRuleMode::Forbid)
            }));
            // A fixed outward direction avoids flipping the escape normal
            // when a deeply embedded hand crosses the ellipsoid's centre.
            let outward = (pivot - Vec3::from_array(torso[2].center)).with_z(0.0).normalize_or_zero();
            let gap = |elbow: Vec3, hand: Vec3| {
                let tip = hand + (hand - elbow).normalize_or_zero() * 0.035;
                let caps = [
                    capsule(elbow, hand, (radius * 0.84).max(0.018)),
                    capsule(hand, tip, (radius * 0.72).max(0.016)),
                ];
                let mut distance = f32::INFINITY;
                for (cap, mask) in caps.iter().zip(blocked) {
                    for (body, check) in torso.iter().zip(mask) {
                        let center = Vec3::from_array(body.center);
                        let start = Vec3::from_array(cap.start);
                        let d = Vec3::from_array(cap.end) - start;
                        let t = ((center - start).dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.);
                        let bound = Vec3::from_array(body.radii).max_element() + cap.radius + 0.005;
                        if check && center.distance_squared(start + t * d) <= bound * bound {
                            distance = distance.min(capsule_vs_ellipsoid(cap, body).signed_distance_m);
                        }
                    }
                }
                distance
            };
            let initial = gap(pivot + e, pivot + w);
            if initial >= 0.005 { continue }
            // Round the crossing over 5 mm. Fade the actual rotations too,
            // since a nearly straight arm can bend even on a tiny IK request.
            let mut retract = if initial < -0.005 {
                -initial
            } else {
                (0.005 - initial).powi(2) / 0.020
            };
            let own_gap = |elbow, hand| {
                let forearm = capsule(elbow, hand, (radius * 0.84).max(0.018));
                own.map(|t| capsule_vs_ellipsoid(&forearm, &t).signed_distance_m)
            };
            let limits = own_gap(pivot + e, pivot + w).map(|d| d.min(0.0));
            let safe = |m, h| own_gap(m, h).into_iter().zip(limits).all(|(d, limit)| d >= limit);
            let original = ids.map(|id| poses.iter().find(|p| p.bone_id == id).and_then(|p| p.local_rotation));
            let lateral = rig.chest.rotation * if side == 0 { Vec3::X } else { Vec3::NEG_X };
            let mut attempt = |retract: f32, weight: f32, sideways: f32| {
                let offset = q.conjugate() * outward * retract + lateral * sideways;
                let target = wrist.native + offset.clamp_length_max(0.24);
                solve_arm(poses, ids, [base, shoulder, elbow, wrist], target, weight, None)?;
                let s = rig.child(poses, base, ids[1])?;
                let m = rig.child(poses, s, ids[2])?;
                let h = rig.child(poses, m, ids[3])?;
                Some((pivot + q * (m.native - s.native), pivot + q * (h.native - s.native)))
            };
            let weight = strength * smootherstep01((0.005 - initial) / 0.010);
            for _ in 0..4 {
                let Some((m, h)) = attempt(retract, 1.0, 0.0) else { break };
                let distance = gap(m, h);
                if distance >= -0.005 || retract >= 0.24 { break }
                retract += -distance;
            }
            let Some((m, h)) = attempt(retract, weight, 0.0) else { continue };
            if !safe(m, h) {
                // Follow a single path: increase the lateral offset continuously,
                // then reduce the bend on that same route if it is still blocked.
                // Both intervals share the same pose at their boundary.
                let sideways = retract.min(0.08);
                if attempt(retract, weight, sideways).is_some_and(|(m, h)| safe(m, h)) {
                    let (mut lo, mut hi) = (0.0, sideways);
                    for _ in 0..10 {
                        let mid = (lo + hi) * 0.5;
                        if attempt(retract, weight, mid).is_some_and(|(m, h)| safe(m, h)) {
                            hi = mid;
                        } else {
                            lo = mid;
                        }
                    }
                    attempt(retract, weight, hi);
                    continue;
                }
                let (mut lo, mut hi) = (0.0, weight);
                for _ in 0..10 {
                    let mid = (lo + hi) * 0.5;
                    if attempt(retract, mid, sideways).is_some_and(|(m, h)| safe(m, h)) {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                if lo > 0.0 {
                    attempt(retract, lo, sideways);
                } else {
                    for (id, rotation) in ids.into_iter().zip(original) {
                        if let Some(p) = poses.iter_mut().find(|p| p.bone_id == id) {
                            p.local_rotation = rotation;
                        }
                    }
                }
            }
        }
    }

    // Rotation interpolation can sweep past the contact plane even when
    // both endpoints are clear. Keep the approaching wrist on the near side.
    pub(crate) fn constrain(self, poses: &mut [BonePoseOverride], heading: Quat, strengths: [f32; 2]) {
        let Some(rig) = Rig::new(self.metrics, Vec3::ZERO, 0, poses) else {
            return;
        };
        let toward = heading.conjugate() * self.toward;
        for ((ids, goal), remaining) in ARMS.into_iter().zip(self.goals).zip(strengths) {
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
            let strength = remaining * weight * smootherstep01(wrist.native.distance(goal) / 0.015);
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

/// Inspect borrowed anchor fields directly. Expanding semantic sockets to
/// owned anchors here would allocate on the playback path.
pub(crate) fn anchored_arm(node: &crate::manifest::NodeSpec, role: &str, side: usize) -> bool {
    let drives = |name: &String| may_drive_arm(side, name);
    node.contact_anchor.iter().chain(&node.contact_anchors).any(|a| {
        (a.source_role == role && a.source_bone.as_ref().is_some_and(drives))
            || (a.target_role == role && a.target_bone.iter().chain(&a.candidate_target_bones).any(drives))
    }) || node.contacts.iter().any(|a| {
        (a.source_role == role && drives(&a.source_socket))
            || (a.target_role == role && (drives(&a.target_socket) || a.candidate_targets.iter().any(drives)))
    })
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
    #[cfg(test)]
    fn chain(self, poses: &[BonePoseOverride]) -> Option<[Joint; 4]> {
        self.bound_chain(poses, &LEGACY, default_biped_rest_positions(self.metrics))
    }

    fn bound_chain<const N: usize, const S: usize>(
        self,
        poses: &[BonePoseOverride],
        binding: &Binding<N, S>,
        rest: [(u16, Vec3); N],
    ) -> Option<[Joint; 4]> {
        let ids = binding.ids(*binding.arms.get(self.side)?);
        for id in binding.ids(binding.spine).into_iter().chain(ids) {
            let mut matches = poses.iter().filter(|p| p.bone_id == id);
            if !Quat::from_array(matches.next()?.local_rotation?).is_normalized()
                || matches.next().is_some()
            {
                return None;
            }
        }
        let rig = BoundRig::bind(binding, rest, self.metrics, Vec3::ZERO, 0, poses)?;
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

/// The entry guards yield each marked arm on the same curve that acquires it.
pub(crate) fn paired_weight(hands: &crate::manifest::PairedHandsSpec, time: f32) -> f32 {
    let outside = (hands.from_sec - time).max(time - hands.to_sec);
    if !time.is_finite() || time <= 0.0 || outside >= hands.blend_sec {
        return 0.0;
    }
    smootherstep01(1.0 - outside.max(0.0) / hands.blend_sec)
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
    fit_bound_hands(
        hands, time, [a, b], [left, right], status, &LEGACY, default_biped_rest_positions,
    )
}

fn fit_bound_hands<const N: usize, const S: usize>(
    hands: &crate::manifest::PairedHandsSpec,
    time: f32,
    [a, b]: [HandFrame; 2],
    [left, right]: [&mut [BonePoseOverride]; 2],
    status: &mut FitStatus,
    binding: &Binding<N, S>,
    rest: impl Fn(SkeletonMetrics) -> [(u16, Vec3); N],
) -> Option<f32> {
    let weight = paired_weight(hands, time);
    if weight <= 0.0 {
        return None;
    }
    *status = FitStatus::InvalidPose;
    let ca = a.bound_chain(left, binding, rest(a.metrics))?;
    let cb = b.bound_chain(right, binding, rest(b.metrics))?;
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
        let ids = binding.ids(binding.arms[frame.side]);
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
    fn paired_solve_follows_shuffled_indices_and_rotated_extra_spine() {
        // Neither pose order nor rest order matches the binding. The fifth spine
        // segment rotates both shoulders, so skipping it changes the measured gap.
        let joints = [
            (104, Some(103)), (202, Some(201)), (303, Some(302)), (101, None),
            (106, Some(105)), (204, Some(203)), (301, Some(106)), (102, Some(101)),
            (203, Some(202)), (105, Some(104)), (304, Some(303)), (201, Some(106)),
            (103, Some(102)), (302, Some(301)),
        ];
        let binding = Binding::<14, 6>::resolve(joints, 101, [204, 304]).unwrap();
        let mut cyclic = joints;
        cyclic[3].1 = Some(106);
        assert!(Binding::<14, 6>::resolve(cyclic, 101, [204, 304]).is_none());
        let mut rest = joints.map(|(id, _)| {
            let position = if id < 200 {
                Vec3::Z * ((id - 101) as f32 * 0.1)
            } else {
                let sign = if id < 300 { 1.0 } else { -1.0 };
                Vec3::Z * 0.5 + Vec3::X * sign * [0.07, 0.2, 0.5, 0.8][(id % 100 - 1) as usize]
            };
            (id, position)
        });
        rest.reverse();
        let mut p = joints.map(|(id, _)| {
            let q = match id {
                105 => Quat::from_rotation_z(0.4),
                203 | 303 => Quat::from_rotation_z(1.0),
                _ => Quat::IDENTITY,
            };
            BonePoseOverride::new(id, Some([0.0; 3]), Some(q.to_array()), 1.0)
        });
        p.rotate_left(3);
        let mut q = p;
        q.reverse();
        let a = HandFrame {
            metrics: SkeletonMetrics::preset_average(), origin: Vec3::ZERO,
            heading: Quat::IDENTITY, side: 0, offset: Vec3::ZERO,
        };
        let mut b = HandFrame { side: 1, ..a };
        let wrist = |frame: HandFrame, poses: &[BonePoseOverride]| {
            frame.bound_chain(poses, &binding, rest).unwrap()[3]
        };
        let initial = wrist(a, &p);
        let expected = Quat::from_rotation_z(0.4) * Vec3::X * 0.5
            + Quat::from_rotation_z(1.4) * Vec3::X * 0.3;
        assert!((initial.native - expected).truncate().length() < 1e-6);
        b.origin = initial.native - wrist(b, &q).native + Vec3::Z * 0.06;
        let hands = crate::manifest::PairedHandsSpec {
            role: "a".into(), bone: "SKEL_L_Hand".into(), offset_m: [0.0; 3],
            other_role: "b".into(), other_bone: "SKEL_R_Hand".into(), other_offset_m: [0.0; 3],
            from_sec: 1.0, to_sec: 2.0, blend_sec: 0.5, max_correction_m: 0.08,
        };
        let mut status = FitStatus::LayerUnavailable;
        assert_eq!(fit_bound_hands(&hands, 1.5, [a, b], [&mut p, &mut q], &mut status,
            &binding, |_| rest), Some(1.0));
        let after = wrist(a, &p);
        assert!(a.marker(after).distance(b.marker(wrist(b, &q))) < 1e-5);
        assert!((after.native.z - initial.native.z - 0.03).abs() < 1e-5);
        assert!(after.rotation.dot(initial.rotation).abs() > 0.99999);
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
        guard.constrain(&mut entering, Quat::IDENTITY, [1.0; 2]);
        let after = native_hand(entering);
        assert!((after.position_vec3() - goal).dot(toward).abs() < 0.001);
        assert!(after.rotation_quat().dot(before.rotation_quat()).abs() > 0.99999);
    }

    #[test]
    fn shared_entry_fades_before_convergence() {
        let metrics = SkeletonMetrics::preset_average();
        let mut end = clip(Vec3::ZERO).sample(0.0).bone_poses;
        let frame = HandFrame {
            metrics, origin: Vec3::ZERO, heading: Quat::IDENTITY, side: 0, offset: Vec3::ZERO,
        };
        for p in &mut end {
            if p.bone_id != SKEL_PELVIS { p.local_translation = None; }
        }
        let wrist = frame.chain(&end).unwrap()[3].native;
        let root = TransformPod::IDENTITY;
        let chest = EntryGuard::torso(&end, metrics, root).unwrap()[2];
        let offset = wrist + Vec3::Y * chest.radii[1] - Vec3::from_array(chest.center);
        let torso = EntryGuard::torso(&end, metrics, TransformPod::from_glam(offset, Quat::IDENTITY)).unwrap();
        let mut start = end.clone();
        start.iter_mut().find(|p| p.bone_id == SKEL_L_UPPER_ARM).unwrap()
            .local_rotation = Some(Quat::from_rotation_x(0.5).to_array());
        let mut blend = crate::inertialize::ActorInertializer::default();
        blend.capture_shared_transition(&start, &end, &end, 1.0 / 60.0, 0.19);
        let mut previous = frame.chain(&start).unwrap()[3].native;
        let mut changed = false;
        for _ in 0..600 {
            let mut poses = blend.apply_with_upper_body_half_life(&end, 1.0 / 60.0, Some(0.36));
            let raw = frame.chain(&poses).unwrap()[3].native;
            EntryGuard::clear_torso(&mut poses, metrics, root, &torso, &[], [blend.entry_weight(); 2]);
            let current = frame.chain(&poses).unwrap()[3].native;
            changed |= current.distance(raw) > 0.005;
            if !blend.is_active() {
                assert!(changed);
                assert_eq!(blend.entry_weight(), 0.0);
                assert_eq!(current, raw);
                assert!(current.distance(previous) < 0.001);
                return;
            }
            previous = current;
        }
        panic!("entry did not converge");
    }

    fn crossing_arm() -> (Vec<BonePoseOverride>, HandFrame, [OrientedEllipsoid; 3]) {
        let mut poses = clip(Vec3::ZERO).sample(0.0).bone_poses;
        let metrics = SkeletonMetrics::preset_average();
        let frame = HandFrame {
            metrics, origin: Vec3::ZERO, heading: Quat::IDENTITY, side: 0, offset: Vec3::ZERO,
        };
        for p in &mut poses {
            if p.bone_id != SKEL_PELVIS { p.local_translation = None; }
            if p.bone_id == SKEL_L_UPPER_ARM || p.bone_id == SKEL_L_FOREARM {
                let angle = if p.bone_id == SKEL_L_UPPER_ARM { 45.0_f32 } else { 135.0 };
                p.local_rotation = Some(Quat::from_rotation_z(angle.to_radians()).to_array());
            }
        }
        let hand = frame.chain(&poses).unwrap()[3].native;
        let chest = EntryGuard::torso(&poses, metrics, TransformPod::IDENTITY).unwrap()[2];
        let offset = hand + Vec3::Y * 0.045 - Vec3::from_array(chest.center);
        let torso = EntryGuard::torso(&poses, metrics, TransformPod::from_glam(offset, Quat::IDENTITY)).unwrap();
        (poses, frame, torso)
    }

    #[test]
    fn shared_entry_leaves_near_clear_arm_untouched() {
        let (mut poses, frame, mut torso) = crossing_arm();
        let original = poses.clone();
        let [_, _, elbow, wrist] = frame.chain(&poses).unwrap();
        let radius = frame.metrics.effective_arm_radius_mm() as f32 * 0.00084;
        let arm = capsule(elbow.native, wrist.native, radius);
        let depth = capsule_vs_ellipsoid(&arm, &torso[2]).signed_distance_m;
        for body in &mut torso {
            body.center[1] += 0.020 - depth;
        }
        let gap = capsule_vs_ellipsoid(&arm, &torso[2]).signed_distance_m;
        assert!((0.005..0.080).contains(&gap), "gap {gap}");
        EntryGuard::clear_torso(&mut poses, frame.metrics, TransformPod::IDENTITY, &torso, &[], [1.0; 2]);
        assert_eq!(poses, original);
    }

    #[test]
    fn shared_entry_respects_allowed_overlap() {
        let (mut poses, frame, torso) = crossing_arm();
        let original = poses.clone();
        let rules = [crate::manifest::ContactRuleSpec {
            part_a: "*".into(), part_b: "*".into(),
            mode: crate::manifest::ContactRuleMode::AllowOverlap, max_depth_mm: None,
        }];
        EntryGuard::clear_torso(&mut poses, frame.metrics, TransformPod::IDENTITY, &torso, &rules, [1.0; 2]);
        assert_eq!(poses, original);
    }

    #[test]
    fn shared_entry_respects_arm_contact_anchor() {
        let node: crate::manifest::NodeSpec = toml::from_str(r#"
id = "reach"
duration_sec = 1.0
clips = []
contact_anchor = { source_role = "a", target_role = "b", kind = "bone_to_bone", source_bone = "SKEL_L_Hand", target_bone = "SKEL_Spine3" }
"#).unwrap();
        let (mut poses, frame, torso) = crossing_arm();
        let original = poses.clone();
        let free = [0, 1].map(|s| !anchored_arm(&node, "a", s));
        assert_eq!(free, [false, true]);
        EntryGuard::clear_torso(&mut poses, frame.metrics, TransformPod::IDENTITY, &torso, &[], free.map(|f| if f { 1.0 } else { 0.0 }));
        assert_eq!(poses, original);
    }

    fn tight_squeeze() -> (Vec<BonePoseOverride>, HandFrame, [OrientedEllipsoid; 3]) {
        let (mut poses, frame, mut torso) = crossing_arm();
        for p in &mut poses {
            let rot = match p.bone_id {
                SKEL_L_CLAVICLE => Quat::from_rotation_y(0.60),
                SKEL_L_UPPER_ARM => Quat::from_rotation_y(-0.60) * Quat::from_rotation_z(-1.10),
                SKEL_L_FOREARM => Quat::from_rotation_z(1.10 - std::f32::consts::PI),
                _ => continue,
            };
            p.local_rotation = Some(rot.to_array());
        }
        let chain = frame.chain(&poses).unwrap();
        let hand = chain[3].native;
        // A tight squeeze puts the full straight-line request inside the
        // actor's own chest. Derive that request from the same proxy gaps.
        torso[2].center = (hand - Vec3::Y * 0.045).to_array();
        torso[2].radii = [0.20; 3];
        (poses, frame, torso)
    }

    #[test]
    fn shared_entry_limits_retraction_at_own_torso() {
        let (mut poses, frame, torso) = tight_squeeze();
        let root = TransformPod::IDENTITY;
        let chain = frame.chain(&poses).unwrap();
        let hand = chain[3].native;
        let r = frame.metrics.effective_arm_radius_mm() as f32 * 0.001;
        let forearm = capsule(chain[2].native, hand, r * 0.84);
        let palm = capsule(hand, hand + (hand - chain[2].native).normalize() * 0.035, r * 0.72);
        let request = [forearm, palm].iter().flat_map(|cap| {
            torso.iter().map(move |body| -capsule_vs_ellipsoid(cap, body).signed_distance_m)
        }).fold(0.0_f32, f32::max);
        assert!((0.18..0.20).contains(&request));
        let own = EntryGuard::torso(&poses, frame.metrics, root).unwrap();
        let gap = |poses: &[BonePoseOverride]| {
            let [_, _, elbow, wrist] = frame.chain(poses).unwrap();
            let radius = frame.metrics.effective_arm_radius_mm() as f32 * 0.00084;
            let cap = capsule(elbow.native, wrist.native, radius);
            own.iter().map(|t| capsule_vs_ellipsoid(&cap, t).signed_distance_m)
                .fold(f32::INFINITY, f32::min)
        };
        let direction = (chain[1].native - Vec3::from_array(torso[2].center)).with_z(0.0).normalize();
        let mut unchecked = poses.clone();
        solve_arm(&mut unchecked, ARMS[0], chain, hand + direction * request, 1.0, None);
        assert!(gap(&poses) > 0.0);
        assert!(gap(&unchecked) < 0.0);
        EntryGuard::clear_torso(&mut poses, frame.metrics, root, &torso, &[], [1.0; 2]);
        assert!(gap(&poses) >= -1e-6);
        assert!(frame.chain(&poses).unwrap()[3].native.distance(chain[3].native) > 0.001);
    }

    #[test]
    fn shared_entry_lateral_route_meets_limited_bend_continuously() {
        let (poses, mut frame, torso) = tight_squeeze();
        let root = TransformPod::IDENTITY;
        // Sweep the obstructing surface out by half a millimetre per tick.
        // Holding the two input skeleton poses fixed isolates the route change.
        let mut previous: Option<[Joint; 4]> = None;
        let mut straight = None;
        let (mut routed, mut limited) = (false, false);
        for width in 120..=700 {
            frame.metrics.chest_width_mm = width;
            let mut current = poses.clone();
            EntryGuard::clear_torso(&mut current, frame.metrics, root, &torso, &[], [1.0; 2]);
            let chain = frame.chain(&current).unwrap();
            let wrist = chain[3].native;
            let initial = *straight.get_or_insert(wrist);
            routed |= wrist.x > initial.x + 0.02 && (wrist.y - initial.y).abs() < 0.002;
            limited |= routed && wrist.y < initial.y - 0.005;
            if let Some(prev) = previous {
                for i in [2, 3] {
                    let delta = chain[i].native.distance(prev[i].native);
                    assert!(delta < 0.005, "width {width}, joint {i} jumped {delta} m");
                }
            }
            previous = Some(chain);
        }
        assert!(routed && limited, "routed={routed}, limited={limited}");
    }

    #[test]
    fn shared_entry_yields_smoothly_to_paired_hands() {
        let (poses, frame, torso) = crossing_arm();
        let hands = crate::manifest::PairedHandsSpec {
            role: "a".into(), bone: "SKEL_L_Hand".into(), offset_m: [0.0; 3],
            other_role: "b".into(), other_bone: "SKEL_R_Hand".into(),
            other_offset_m: [0.0; 3], from_sec: 1.0, to_sec: 2.0,
            blend_sec: 0.5, max_correction_m: 0.08,
        };
        let original = frame.chain(&poses).unwrap()[3].native;
        let mut previous: Option<Vec3> = None;
        for tick in 29..=151 {
            let time = tick as f32 / 60.0;
            let mut current = poses.clone();
            let remaining = 1.0 - paired_weight(&hands, time);
            EntryGuard::clear_torso(&mut current, frame.metrics, TransformPod::IDENTITY,
                &torso, &[], [remaining, 1.0]);
            let wrist = frame.chain(&current).unwrap()[3].native;
            if let Some(last) = previous {
                assert!(last.distance(wrist) < 0.012, "tick {tick}");
            }
            if (60..=120).contains(&tick) {
                assert_eq!(wrist, original);
            } else if tick == 30 || tick == 150 {
                assert!(wrist.distance(original) > 0.01);
            }
            previous = Some(wrist);
        }
    }

    #[test]
    fn shared_entry_dead_blend_does_not_rearm_guards() {
        let (end, frame, torso) = crossing_arm();
        let mut start = end.clone();
        start.iter_mut().find(|p| p.bone_id == SKEL_L_UPPER_ARM).unwrap()
            .local_rotation = Some(Quat::IDENTITY.to_array());
        let dt = 1.0 / 60.0;
        let mut blend = crate::inertialize::ActorInertializer::default();
        blend.capture_shared_transition(&start, &end, &end, dt, 0.19);
        assert!(blend.entry_weight() > 0.0);
        for _ in 0..600 {
            blend.apply_with_upper_body_half_life(&end, dt, Some(0.36));
            if !blend.is_active() { break }
        }
        assert!(!blend.is_active());
        let mut jumped = end.clone();
        jumped.iter_mut().find(|p| p.bone_id == SKEL_L_HAND).unwrap()
            .local_rotation = Some(Quat::from_rotation_z(2.8).to_array());
        let mut pose = blend.apply_with_upper_body_half_life(&jumped, dt, Some(0.36));
        assert!(blend.is_active());
        assert!(!blend.is_shared_entry());
        assert_eq!(blend.entry_weight(), 0.0);
        let raw = pose.clone();
        EntryGuard::clear_torso(&mut pose, frame.metrics, TransformPod::IDENTITY,
            &torso, &[], [blend.entry_weight(); 2]);
        assert_eq!(pose, raw);
        EntryGuard::clear_torso(&mut pose, frame.metrics, TransformPod::IDENTITY,
            &torso, &[], [1.0; 2]);
        assert_ne!(pose, raw, "the crossing must actually exercise the guard");
        blend.capture_shared_transition(&start, &end, &end, dt, 0.19);
        blend.capture_transition(&start, &end, 0.19);
        assert_eq!(blend.entry_weight(), 0.0);
    }

    #[test]
    fn shared_entry_clears_partner_torso_without_head_goal() {
        use crate::inertialize::ActorInertializer;
        let a = SkeletonMetrics::preset_average();
        let b = SkeletonMetrics::preset_muscular();
        let root = TransformPod::IDENTITY;
        for (metrics, partner) in [(a, b), (b, a)] {
            let frame = HandFrame {
                metrics, origin: Vec3::ZERO, heading: Quat::IDENTITY,
                side: 0, offset: Vec3::ZERO,
            };
            // Rotate a straight arm up through the near side of the chest.
            // There are no pins, paired markers or head targets in this sweep.
            let pose_at = |angle| {
                let mut poses = clip(Vec3::ZERO).sample(0.0).bone_poses;
                for p in &mut poses {
                    if p.bone_id != SKEL_PELVIS { p.local_translation = None; }
                    if p.bone_id == SKEL_L_UPPER_ARM {
                        let rot = Quat::from_rotation_x(angle)
                            * Quat::from_rotation_z(std::f32::consts::FRAC_PI_2);
                        p.local_rotation = Some(rot.to_array());
                    } else if p.bone_id == SKEL_L_FOREARM {
                        p.local_rotation = Some(Quat::IDENTITY.to_array());
                    }
                }
                poses
            };
            let mid = pose_at(0.0);
            let wrist = frame.chain(&mid).unwrap()[3].native;
            let chest = EntryGuard::torso(&mid, partner, root).unwrap()[2];
            let offset = wrist + Vec3::new(-0.14, 0.06, 0.0) - Vec3::from_array(chest.center);
            let torso = EntryGuard::torso(
                &mid, partner, TransformPod::from_glam(offset, Quat::IDENTITY),
            ).unwrap();
            let gap = |chain: [Joint; 4]| {
                let e = chain[2].native;
                let h = chain[3].native;
                let r = metrics.effective_arm_radius_mm() as f32 * 0.001;
                let caps = [
                    capsule(e, h, r * 0.84),
                    capsule(h, h + (h - e).normalize() * 0.035, r * 0.72),
                ];
                caps.iter().flat_map(|c| torso.iter().map(move |t| {
                    capsule_vs_ellipsoid(c, t).signed_distance_m
                })).fold(f32::INFINITY, f32::min)
            };
            let (start, end) = (pose_at(-0.95), pose_at(0.95));
            assert!(gap(frame.chain(&start).unwrap()) > 0.0);
            assert!(gap(frame.chain(&end).unwrap()) > 0.0);
            for fps in [30, 60, 120] {
                let mut blend = ActorInertializer::default();
                blend.capture_shared_transition(&start, &end, &end, 1.0 / fps as f32, 0.19);
                let mut failed_without = false;
                for tick in 0..3 * fps {
                    let mut poses = blend.apply_with_upper_body_half_life(
                        &end, 1.0 / fps as f32, Some(0.36),
                    );
                    let before = frame.chain(&poses).unwrap();
                    failed_without |= gap(before) < -0.015;
                    EntryGuard::clear_torso(&mut poses, metrics, root, &torso, &[], [blend.entry_weight(); 2]);
                    let after = frame.chain(&poses).unwrap();
                    assert!(gap(after) >= -0.015, "{fps} Hz tick {tick}: {}", gap(after));
                    for i in 1..=2 {
                        let length = |j: [Joint; 4]| j[i].native.distance(j[i + 1].native);
                        assert!((length(before) - length(after)).abs() < 1e-5);
                    }
                    assert!(before[3].rotation.dot(after[3].rotation).abs() > 0.99999);
                }
                assert!(failed_without, "control did not cross at {fps} Hz");
            }
        }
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
