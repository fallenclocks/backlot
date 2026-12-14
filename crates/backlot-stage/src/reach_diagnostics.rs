//! Independent lower bounds and measured residuals for the offline alignment plan.
//! Timing never filters the solve, the full error totals or the strict CLI gate.
use crate::{
    bclip::Bclip,
    motion_events::{evaluate, Events, Options, Paths},
    reach_bounds::{bounds, Arm, Bounds, Endpoint},
    support_alignment::{align_motion, Contact, Role},
};
use backlot_bridge::{bone_name_to_id, bones::*};
use glam::Vec3;
use serde::Serialize;
use std::collections::BTreeSet;

/// Roundoff guard for lower-bound attribution only. The requested gate is exact.
const ROUNDING_MM: f32 = 0.01;

fn rounding_mm(magnitude_mm: f32) -> f32 {
    ROUNDING_MM.max(8. * f32::EPSILON * magnitude_mm.abs())
}

#[derive(Debug, Serialize)]
pub struct Limb {
    pub role: String,
    pub joint: String,
    pub least_extension_slack_mm: f32,
    pub extension_tick: u32,
    pub least_flexion_slack_mm: f32,
    pub flexion_tick: u32,
}

#[derive(Debug, Serialize)]
pub struct Peak {
    pub tick: u32,
    pub before_mm: f32,
    pub after_mm: f32,
    pub bounds: Bounds,
}

#[derive(Debug, Clone, Copy)]
pub enum LimitingBound {
    MovementBudget(f32),
    ArmReach(f32),
}

impl Peak {
    /// Independent lower bounds that exceed the limit beyond solver roundoff.
    /// A missing bound is inconclusive, even when the measured pose failed.
    pub fn limiting_bound(&self, limit_mm: f32) -> Option<LimitingBound> {
        let guarded = limit_mm + rounding_mm(limit_mm);
        if self.bounds.budget_mm > guarded {
            Some(LimitingBound::MovementBudget(self.bounds.budget_mm))
        } else if self.bounds.anatomy_mm > guarded {
            Some(LimitingBound::ArmReach(self.bounds.anatomy_mm))
        } else {
            None
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SharedRoot {
    pub ticks: [u32; 2],
    pub minimum_peak_mm: f32,
}

#[derive(Clone, Copy)]
struct Demand {
    tick: u32,
    drift: Vec3,
    joint_cap_m: f32,
}

// For a fixed pair the root difference is constant through time. Subtract
// two residual vectors to cancel it. By the triangle inequality, at least
// one residual has magnitude >= (|d_i-d_j| - cap_i - cap_j)/2.
// Six axis extrema provide a bounded set of witnesses. Failure to find a
// conflict does not exclude another pair of ticks or a different contact.
#[derive(Default)]
struct Extrema(Option<[Demand; 6]>);

impl Extrema {
    fn observe(&mut self, d: Demand) {
        let points = self.0.get_or_insert([d; 6]);
        for axis in 0..3 {
            if d.drift[axis] < points[axis].drift[axis] {
                points[axis] = d;
            }
            if d.drift[axis] > points[axis + 3].drift[axis] {
                points[axis + 3] = d;
            }
        }
    }

    fn witness(&self) -> Option<SharedRoot> {
        let points = self.0.as_ref()?;
        let mut result = None;
        let mut largest = 0.;
        for (i, a) in points.iter().enumerate() {
            for b in &points[..i] {
                let bound = (a.drift.distance(b.drift) - a.joint_cap_m - b.joint_cap_m) * 500.;
                if bound > largest {
                    largest = bound;
                    result = Some(SharedRoot {
                        ticks: [a.tick.min(b.tick), a.tick.max(b.tick)],
                        minimum_peak_mm: bound,
                    });
                }
            }
        }
        result
    }
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub shared_root: Option<SharedRoot>,
    pub samples: usize,
    pub within_limit: usize,
    pub budget_misses: usize,
    pub arm_reach_misses: usize,
    pub unresolved_misses: usize,
    pub max_budget_mm: f32,
    pub max_anatomy_mm: f32,
    pub peak: Option<Peak>,
}

impl Summary {
    fn add(&mut self, tick: u32, before: f32, after: f32, b: Bounds, limit: f32) {
        self.samples += 1;
        if after <= limit {
            self.within_limit += 1;
        } else if b.budget_mm > limit + rounding_mm(limit) {
            self.budget_misses += 1;
        } else if b.anatomy_mm > limit + rounding_mm(limit) {
            self.arm_reach_misses += 1;
        } else {
            self.unresolved_misses += 1;
        }
        self.max_budget_mm = self.max_budget_mm.max(b.budget_mm);
        self.max_anatomy_mm = self.max_anatomy_mm.max(b.anatomy_mm);
        if self.peak.as_ref().is_none_or(|p| p.after_mm < after) {
            self.peak = Some(Peak {
                tick,
                before_mm: before,
                after_mm: after,
                bounds: b,
            });
        }
    }
}

#[derive(Debug, Serialize)]
pub struct PairReach {
    pub full: Summary,
    /// Absent if neither a label nor a detected interval covers a sample.
    pub active: Option<Summary>,
}

#[derive(Debug, Serialize)]
pub struct Reach {
    pub limit_mm: f32,
    pub limbs: Vec<Limb>,
    pub missing_chains: Vec<(String, String)>,
    /// Same order as the timing report.
    pub pairs: Vec<PairReach>,
    pub full_passed: Option<bool>,
    pub active_passed: Option<bool>,
    pub active_pairs: usize,
    pub limited_roots: usize,
    pub rejected_hands: usize,
}

const CHAINS: [(u16, u16, u16); 4] = [
    (SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND),
    (SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND),
    (SKEL_L_THIGH, SKEL_L_CALF, SKEL_L_FOOT),
    (SKEL_R_THIGH, SKEL_R_CALF, SKEL_R_FOOT),
];

fn slack(role: &Role, path: &Paths, chain: (u16, u16, u16)) -> Result<Limb, String> {
    let (root, mid, end) = chain;
    let joint = bone_id_to_name(end).unwrap().to_owned();
    let mut limb = Limb {
        role: role.role.clone(),
        joint,
        least_extension_slack_mm: f32::INFINITY,
        extension_tick: 0,
        least_flexion_slack_mm: f32::INFINITY,
        flexion_tick: 0,
    };
    for (tick, &p) in path[&root].iter().enumerate() {
        let q = path[&mid][tick];
        let r = path[&end][tick];
        let (u, l, d) = (p.distance(q), q.distance(r), p.distance(r));
        if u.min(l) * role.scale <= 1e-4 {
            return Err(format!(
                "degenerate chain for {} {} at tick {tick}",
                role.role, limb.joint
            ));
        }
        let extension = (u + l - d).max(0.) * role.scale * 1000.;
        let flexion = (d - (u - l).abs()).max(0.) * role.scale * 1000.;
        if extension < limb.least_extension_slack_mm {
            limb.least_extension_slack_mm = extension;
            limb.extension_tick = tick as u32;
        }
        if flexion < limb.least_flexion_slack_mm {
            limb.least_flexion_slack_mm = flexion;
            limb.flexion_tick = tick as u32;
        }
    }
    Ok(limb)
}

fn endpoint(
    role: &Role,
    path: &Paths,
    bone: u16,
    tick: usize,
    moving: &BTreeSet<u16>,
) -> (Vec3, Endpoint) {
    let p = path[&bone][tick];
    let mut ep = Endpoint {
        support: role.support,
        root_m: role.max_root_m,
        hand_m: 0.,
        arm: None,
    };
    for &(u, m, h) in &CHAINS[..2] {
        if !moving.contains(&h) {
            continue;
        }
        let upper = path[&u][tick];
        let fore = path[&m][tick];
        let upper_m = upper.distance(fore) * role.scale;
        if bone == h {
            ep.hand_m = role.max_hand_m;
            ep.arm = Some(Arm {
                shoulder_to_hand: (p - upper) * role.scale,
                upper_m,
                lower_m: fore.distance(p) * role.scale,
            });
        } else if bone == m {
            // A moving wrist can move the elbow across the full upper-arm
            // diameter. Treating an elbow anchor as locked would overstate error.
            ep.hand_m = 2. * upper_m;
        }
    }
    ((p - Vec3::from_array(role.pivot_m)) * (role.scale - 1.), ep)
}

/// Analyze one take with the same scale, clock, pivots and movement limits as align-motion.
pub fn diagnose(
    roles: &[Role],
    clips: &[Bclip],
    contacts: &[Contact],
    options: &Options,
    limit_mm: f32,
) -> Result<(Events, Reach), String> {
    if !limit_mm.is_finite() || limit_mm < 0. {
        return Err("expected a finite nonnegative tolerance".into());
    }
    let (events, paths) = evaluate(roles, clips, contacts, options)?;
    let mut result = Reach {
        limit_mm,
        limbs: vec![],
        missing_chains: vec![],
        pairs: vec![],
        full_passed: None,
        active_passed: None,
        active_pairs: 0,
        limited_roots: 0,
        rejected_hands: 0,
    };
    for ((role, c), path) in roles.iter().zip(clips).zip(&paths) {
        for triple @ (u, m, h) in CHAINS {
            if [u, m, h]
                .iter()
                .all(|id| c.tracks.iter().any(|t| t.bone_id == *id))
            {
                result.limbs.push(slack(role, path, triple)?);
            } else {
                result
                    .missing_chains
                    .push((role.role.clone(), bone_id_to_name(h).unwrap().to_owned()));
            }
        }
    }
    if contacts.is_empty() {
        return Ok((events, result));
    }
    let plan = align_motion(roles, clips, contacts)?;
    result.limited_roots = plan.limited_root_count;
    result.rejected_hands = plan.rejected_hand_targets;
    result.full_passed = Some(plan.peak_after_mm <= limit_mm);
    let mut moving = vec![BTreeSet::new(); roles.len()];
    let mut resolve = |anchor: &crate::support_alignment::Anchor| {
        // evaluate has already validated this exact contact against the clip.
        let i = roles.iter().position(|r| r.role == anchor.role).unwrap();
        let id = bone_name_to_id(&anchor.bone).unwrap();
        if roles[i].max_hand_m > 0. {
            moving[i].insert(id);
        }
        (i, id)
    };
    let pairs = contacts
        .iter()
        .map(|c| (resolve(&c.a), resolve(&c.b)))
        .collect::<Vec<_>>();
    for (index, ((a, u), (b, v))) in pairs.into_iter().enumerate() {
        let mut full = Summary::default();
        let mut active = Summary::default();
        let mut all_demands = Extrema::default();
        let mut active_demands = Extrema::default();
        let intervals = &events.contacts[index].intervals;
        let mut ranges = intervals.iter().peekable();
        for (t, frame) in plan.frames.iter().enumerate() {
            let (da, left) = endpoint(&roles[a], &paths[a], u, t, &moving[a]);
            let (db, right) = endpoint(&roles[b], &paths[b], v, t, &moving[b]);
            let bound = bounds(da - db, left, right)?;
            let (before, after) = (frame.before_mm[index], frame.after_mm[index]);
            if !after.is_finite() || after + rounding_mm(before.max(after)) < bound.minimum_mm {
                return Err(format!(
                    "inconsistent reach evidence at contact {index}, tick {t}"
                ));
            }
            let demand = Demand {
                tick: frame.tick,
                drift: da - db,
                joint_cap_m: left.hand_m + right.hand_m,
            };
            all_demands.observe(demand);
            full.add(frame.tick, before, after, bound, limit_mm);
            if ranges.peek().is_some_and(|span| span[1] < frame.tick) {
                ranges.next();
            }
            if ranges.peek().is_some_and(|span| span[0] <= frame.tick) {
                active_demands.observe(demand);
                active.add(frame.tick, before, after, bound, limit_mm);
            }
        }
        full.shared_root = all_demands.witness();
        active.shared_root = active_demands.witness();
        for summary in [&full, &active] {
            if let (Some(w), Some(p)) = (&summary.shared_root, &summary.peak) {
                if w.minimum_peak_mm > p.after_mm + rounding_mm(p.before_mm.max(p.after_mm)) {
                    return Err(format!(
                        "inconsistent shared root evidence at contact {index}"
                    ));
                }
            }
        }
        if active.samples > 0 {
            result.active_pairs += 1;
            result.active_passed =
                Some(result.active_passed.unwrap_or(true) && active.within_limit == active.samples);
        }
        result.pairs.push(PairReach {
            full,
            active: (active.samples > 0).then_some(active),
        });
    }
    Ok((events, result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_alignment::Support;

    #[test]
    fn incompatible_ticks_require_nonzero_peak_after_both_hands_spend_their_caps() {
        let mut e = Extrema::default();
        let left = Endpoint {
            support: Support::Free,
            root_m: 0.2,
            hand_m: 0.03,
            arm: None,
        };
        let right = Endpoint {
            hand_m: 0.02,
            ..left
        };
        for (t, d) in [(2, -0.1), (3, 0.), (8, 0.1)] {
            let drift = Vec3::X * d;
            assert_eq!(bounds(drift, left, right).unwrap().minimum_mm, 0.);
            e.observe(Demand {
                tick: t,
                drift,
                joint_cap_m: left.hand_m + right.hand_m,
            });
        }
        let w = e.witness().unwrap();
        assert_eq!(w.ticks, [2, 8]);
        assert!((w.minimum_peak_mm - 50.).abs() < 0.001);
    }

    #[test]
    fn an_elbow_anchor_on_an_adjustable_arm_cannot_be_counted_as_locked() {
        let role = Role {
            role: "a".into(),
            support: Support::Fixed,
            scale: 1.,
            pivot_m: [0.; 3],
            max_root_m: 0.,
            max_hand_m: 0.1,
        };
        let path = Paths::from([
            (SKEL_L_UPPER_ARM, vec![Vec3::ZERO]),
            (SKEL_L_FOREARM, vec![Vec3::X * 0.25]),
        ]);
        let (_, e) = endpoint(
            &role,
            &path,
            SKEL_L_FOREARM,
            0,
            &BTreeSet::from([SKEL_L_HAND]),
        );
        assert_eq!(e.hand_m, 0.5);
        let (_, locked) = endpoint(&role, &path, SKEL_L_FOREARM, 0, &BTreeSet::new());
        assert_eq!(locked.hand_m, 0.);
    }
}
