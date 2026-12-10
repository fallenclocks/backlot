//! Hand clearance for a held probe feeding an insertion contact.
//!
//! The grasp solver chooses where along a prop the hand sits; the corridor solver chooses how
//! deep the prop's tip goes. This module ties the two together: it derives what a corridor
//! contact demands of the hand holding its probe ([`insertion_demand_for_contact`]) so
//! [`crate::grasp::plan_grasp_for_insertion`] can keep the hand's leading edge in front of the
//! opening, and it measures the resulting clearance against a solved probe pose
//! ([`hand_entry_clearance_m`]).

use backlot_bridge::{
    resolve_bone_id, ActorSnapshot, AttachedPropSnapshot, EntityHandle, InternedId,
    SkeletonMetrics, WorldSnapshot,
};
use glam::{Quat, Vec3};

use crate::{
    body_profile::ResolvedBodyProfile,
    corridor::{compute_tapered_shoulder_stop_depth, resolve_semantic_landmark_pre_ik_with_profile},
    grasp::{HandAxialExtent, InsertionClearanceDemand, InsertionGripPlan},
    manifest::{ContactAnchorSpec, SocketSpec},
};

/// Standoff the hand keeps in front of an opening's entry plane when nothing around the opening
/// can be measured.
///
/// The entry plane passes through the opening's centre, but the body around an opening stands
/// proud of it: in front of a mouth the upper lip and philtrum curve forward to the nose, whose
/// tip projects roughly 10-20 mm ahead of the lip line in adults; the rim of other openings
/// bulges forward as it dilates around the probe. 15 mm is the middle of that range. Used only
/// when the target has no measurable landmark ([`measured_entry_surface_relief_m`]).
pub const ENTRY_SURFACE_RELIEF_M: f32 = 0.015;

/// Largest facial relief accepted from a measurement (beyond this the landmark is not in front
/// of the opening it is being measured against).
const MAX_MEASURED_RELIEF_M: f32 = 0.06;

/// Identity of a held-probe corridor engagement: `(source actor, target actor, source socket
/// hash, target socket/bone hash)`.
pub type ProbeGripKey = (EntityHandle, EntityHandle, InternedId, InternedId);

/// Grasp plan for a held probe, decided once per corridor contact engagement and kept while the
/// static inputs it was decided from are unchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbeGripClearance {
    /// Authored (or archetype default) grip station as a fraction of prop length from the base.
    pub preferred_station_fraction: Option<f32>,
    /// Station the prop is seated at (`None` for an explicitly authored prop pose).
    pub station_fraction: Option<f32>,
    pub min_depth_m: f32,
    /// Max depth after the engine's own limits, before the hand-clearance clamp.
    pub requested_max_depth_m: f32,
    /// Max depth the contact may reach with this grasp.
    pub effective_max_depth_m: f32,
    pub standoff_m: f32,
    /// `true` when the standoff came from a target landmark, `false` for
    /// [`ENTRY_SURFACE_RELIEF_M`].
    pub standoff_measured: bool,
    pub station_moved: bool,
    pub depth_clamped: bool,
    /// Solved hand surface and its extent along the prop at the planned station.
    pub hand: HandAxialExtent,
    /// Signed distance of the hand's leading edge in front of the entry plane on the last tick
    /// the probe effector was driven (`NaN` when it was not).
    pub last_hand_entry_clearance_m: f32,
    /// Smallest [`Self::last_hand_entry_clearance_m`] over the engagement (`+inf` until measured).
    pub min_hand_entry_clearance_m: f32,
    /// Hand bone the probe hangs off and the opening's entry point / inward axis on the last
    /// measured tick, so a solved hand pose can be checked against the same plane.
    pub source_bone_id: u16,
    pub last_entry_world: [f32; 3],
    pub last_inward_world: [f32; 3],
    fingerprint: [f32; 8],
}

impl ProbeGripClearance {
    pub fn from_plan(plan: &InsertionGripPlan, standoff_measured: bool, fingerprint: [f32; 8]) -> Self {
        Self {
            preferred_station_fraction: plan.preferred_station_fraction,
            station_fraction: plan.station_fraction,
            min_depth_m: plan.min_depth_m,
            requested_max_depth_m: plan.requested_max_depth_m,
            effective_max_depth_m: plan.effective_max_depth_m,
            standoff_m: plan.standoff_m,
            standoff_measured,
            station_moved: plan.station_moved,
            depth_clamped: plan.depth_clamped,
            hand: plan.grasp.hand_extent,
            last_hand_entry_clearance_m: f32::NAN,
            min_hand_entry_clearance_m: f32::INFINITY,
            source_bone_id: 0,
            last_entry_world: [0.0; 3],
            last_inward_world: [0.0, 1.0, 0.0],
            fingerprint,
        }
    }

    /// Whether this plan was decided from the same static inputs.
    pub fn matches(&self, fingerprint: &[f32; 8]) -> bool {
        self.fingerprint
            .iter()
            .zip(fingerprint.iter())
            .all(|(a, b)| (a - b).abs() <= 1e-4 || (a.is_nan() && b.is_nan()))
    }

    /// Measure and record this tick's clearance for a hand of bone `source_bone_id` posed at
    /// `hand_pos_world` / `hand_rot_world` against the opening at `entry_world` (inward axis
    /// `inward_world`).
    pub fn record_clearance(
        &mut self,
        source_bone_id: u16,
        hand_pos_world: Vec3,
        hand_rot_world: Quat,
        entry_world: Vec3,
        inward_world: Vec3,
    ) {
        let inward = inward_world.normalize_or(Vec3::Y);
        let clearance_m =
            hand_entry_clearance_m(&self.hand, hand_pos_world, hand_rot_world, entry_world, inward);
        self.source_bone_id = source_bone_id;
        self.last_entry_world = entry_world.to_array();
        self.last_inward_world = inward.to_array();
        self.last_hand_entry_clearance_m = clearance_m;
        if clearance_m.is_finite() {
            self.min_hand_entry_clearance_m = self.min_hand_entry_clearance_m.min(clearance_m);
        }
    }

    /// Clearance of a hand posed at `hand_pos_world` / `hand_rot_world` against the entry plane
    /// recorded on the last measured tick (`None` when the probe was not driven that tick).
    pub fn clearance_for_hand_pose(&self, hand_pos_world: Vec3, hand_rot_world: Quat) -> Option<f32> {
        if !self.last_hand_entry_clearance_m.is_finite() {
            return None;
        }
        let c = hand_entry_clearance_m(
            &self.hand,
            hand_pos_world,
            hand_rot_world,
            Vec3::from_array(self.last_entry_world),
            Vec3::from_array(self.last_inward_world),
        );
        c.is_finite().then_some(c)
    }
}

/// Static inputs a held-probe plan depends on: prop length and radius, hand side, phalanx
/// count, whether the prop pose is authored, and the contact's authored depth range.
pub fn probe_grip_fingerprint(
    prop_length_m: f32,
    prop_radius_m: f32,
    right_hand: bool,
    four_phalanx: bool,
    explicit_pose: bool,
    anchor: &ContactAnchorSpec,
    corridor_socket: Option<&SocketSpec>,
) -> [f32; 8] {
    let flag = |b: bool| if b { 1.0 } else { 0.0 };
    [
        prop_length_m,
        prop_radius_m,
        flag(right_hand),
        flag(four_phalanx),
        flag(explicit_pose),
        anchor
            .min_depth_m
            .or_else(|| corridor_socket.and_then(|s| s.min_depth_m))
            .unwrap_or(0.0),
        anchor
            .max_depth_m
            .or_else(|| corridor_socket.and_then(|s| s.max_depth_m))
            .unwrap_or(0.15),
        corridor_socket
            .and_then(|s| s.entry_radius_m)
            .unwrap_or(0.03),
    ]
}

/// Target-size scale the corridor solver applies to an opening's radius and depth range.
pub fn corridor_parent_scale(dst_skeleton: SkeletonMetrics) -> f32 {
    let avg_pelvis_mm = SkeletonMetrics::preset_average().pelvis_height_mm.max(1) as f32;
    if dst_skeleton.pelvis_height_mm > 0 {
        (dst_skeleton.pelvis_height_mm as f32 / avg_pelvis_mm).clamp(0.75, 1.35)
    } else {
        1.0
    }
}

/// Probe length the corridor solver measures a tapered probe's radius profile over.
pub fn corridor_probe_length_m(
    measured_prop: Option<&AttachedPropSnapshot>,
    probe_socket: Option<&SocketSpec>,
) -> f32 {
    measured_prop
        .map(|p| (2.0 * p.bounds_half_extents[2].max(p.bounds_half_extents[1])).clamp(0.05, 0.60))
        .or_else(|| {
            probe_socket
                .filter(|s| !s.chain_bones.is_empty())
                .map(|s| s.segment_lengths_m.iter().copied().sum::<f32>().clamp(0.05, 0.60))
        })
        .unwrap_or(0.218)
}

/// How far in front of `landmark`'s entry plane the target's face stands, measured from the
/// nose tip (the most protruding facial landmark near the mouth) when the target exposes it:
/// a body-profile `face.nose_tip` landmark or a live `@role:face.nose_tip` bone. `None` when the
/// opening is not facial or either point cannot be measured.
pub fn measured_entry_surface_relief_m(
    world: &WorldSnapshot,
    dst_actor: &ActorSnapshot,
    dst_profile: Option<&ResolvedBodyProfile>,
    landmark: &str,
) -> Option<f32> {
    let landmark = landmark.trim();
    if !landmark.starts_with("face.") || landmark == "face.nose_tip" {
        return None;
    }
    let bones = world.pre_ik_bones_for(dst_actor);
    let has_bone = |name: &str| {
        let id = resolve_bone_id(name);
        bones.iter().any(|&(b, tf)| b == id && tf.position_vec3().is_finite())
    };
    let custom_ok = |name: &str| {
        dst_profile
            .and_then(|p| p.custom_landmarks.get(name))
            .is_some_and(|c| has_bone(&c.parent_bone))
    };
    let head = bones
        .iter()
        .find(|&&(b, _)| b == resolve_bone_id("SKEL_Head"))
        .map(|&(_, tf)| tf);
    let (fb_pos, fb_rot) = head.map_or(
        (dst_actor.root.position_vec3(), dst_actor.root.rotation_quat()),
        |tf| (tf.position_vec3(), tf.rotation_quat()),
    );

    let nose_measured = custom_ok("face.nose_tip") || has_bone("@role:face.nose_tip");
    if !nose_measured {
        return None;
    }
    let nose = resolve_semantic_landmark_pre_ik_with_profile(
        world,
        dst_actor,
        "face.nose_tip",
        dst_profile,
        fb_pos,
        fb_rot,
    );
    let entry = resolve_semantic_landmark_pre_ik_with_profile(
        world, dst_actor, landmark, dst_profile, fb_pos, fb_rot,
    );
    if !(custom_ok(landmark) || entry.used_live_facial_bones) {
        return None;
    }
    let relief = (nose.position_world - entry.position_world).dot(entry.outward_normal_world);
    relief
        .is_finite()
        .then(|| relief.clamp(0.0, MAX_MEASURED_RELIEF_M))
}

/// Static opening geometry the corridor solver limits depth with.
#[derive(Debug, Clone, Copy)]
pub struct CorridorDepthContext<'a> {
    pub anchor: &'a ContactAnchorSpec,
    pub corridor_socket: Option<&'a SocketSpec>,
    /// Opening radius from the target's runtime socket, when it publishes one.
    pub runtime_opening_radius_m: Option<f32>,
    pub parent_scale: f32,
    /// Probe radius profile, base (index 0) to tip.
    pub probe_radii_base_to_tip_m: &'a [f32],
    pub probe_length_m: f32,
}

/// `(min_depth_m, max_depth_m)` the corridor solver will allow, in meters at the target's
/// scale: the authored depth range, then the radius shoulder stop where the probe's taper
/// exceeds the opening's safe dilation. Mirrors `solve_corridor_contact_tapered`.
pub fn corridor_depth_limits_m(ctx: &CorridorDepthContext<'_>) -> (f32, f32) {
    let scale = if ctx.parent_scale.is_finite() && ctx.parent_scale > 0.0 {
        ctx.parent_scale.clamp(0.25, 4.0)
    } else {
        1.0
    };
    let min_depth = ctx
        .anchor
        .min_depth_m
        .or_else(|| ctx.corridor_socket.and_then(|s| s.min_depth_m))
        .unwrap_or(0.0);
    let max_depth = ctx
        .anchor
        .max_depth_m
        .or_else(|| ctx.corridor_socket.and_then(|s| s.max_depth_m))
        .unwrap_or(0.15);
    let min_m = if min_depth.is_finite() { min_depth * scale } else { 0.0 };
    let mut max_m = if max_depth.is_finite() {
        (max_depth * scale).max(min_m)
    } else {
        min_m
    };
    if !ctx.probe_radii_base_to_tip_m.is_empty() {
        let entry_r = ctx
            .runtime_opening_radius_m
            .filter(|r| r.is_finite() && *r > 1e-4)
            .map(|r| r.clamp(0.004, 0.20))
            .or_else(|| ctx.corridor_socket.and_then(|s| s.entry_radius_m))
            .unwrap_or(0.03);
        let entry_r_scaled = if entry_r.is_finite() {
            (entry_r * scale).max(1e-4)
        } else {
            1e-4 * scale
        };
        let max_safe = ctx
            .corridor_socket
            .and_then(|s| s.max_stretch_ratio)
            .filter(|v| v.is_finite() && *v >= 1.0)
            .map_or(entry_r_scaled * 1.45, |r| entry_r_scaled * r.clamp(1.0, 4.0));
        let tip_to_base: Vec<f32> = ctx.probe_radii_base_to_tip_m.iter().rev().copied().collect();
        if let Some(stop) =
            compute_tapered_shoulder_stop_depth(&tip_to_base, ctx.probe_length_m, max_safe)
        {
            max_m = max_m.min(stop).max(0.0);
        }
    }
    (min_m.min(max_m), max_m)
}

/// What a corridor contact demands of the hand holding its probe: the solver's depth limits and
/// the standoff (measured facial relief, else [`ENTRY_SURFACE_RELIEF_M`]). Returns the demand and
/// whether the standoff was measured.
pub fn insertion_demand_for_contact(
    ctx: &CorridorDepthContext<'_>,
    measured_relief_m: Option<f32>,
) -> (InsertionClearanceDemand, bool) {
    let (min_depth_m, max_depth_m) = corridor_depth_limits_m(ctx);
    let (standoff_m, measured) =
        measured_relief_m.map_or((ENTRY_SURFACE_RELIEF_M, false), |r| (r, true));
    (
        InsertionClearanceDemand {
            min_depth_m,
            max_depth_m,
            standoff_m,
        },
        measured,
    )
}

/// Radius (meters) around an opening's axis within which a hand counts as being in front of the
/// body around it. Matches the head proxy capsule radius (`ActorBodyVolume::head`, 95 mm): a hand
/// farther than this from the mouth axis is beside or below the head, not against the face.
pub const ENTRY_LATERAL_EXTENT_M: f32 = 0.095;

/// Signed distance (meters) of the hand's leading edge in front of an entry plane, for a hand
/// at `hand_pos_world` / `hand_rot_world` and an opening at `entry_pos_world` whose inward axis
/// is `inward_world`. Positive while every hand-surface sphere is outside the opening. Only
/// spheres within [`ENTRY_LATERAL_EXTENT_M`] of the opening's axis count; `+inf` when none are
/// (the hand is not in front of the opening), `NaN` without a hand surface.
pub fn hand_entry_clearance_m(
    hand: &HandAxialExtent,
    hand_pos_world: Vec3,
    hand_rot_world: Quat,
    entry_pos_world: Vec3,
    inward_world: Vec3,
) -> f32 {
    if hand.surface_point_count == 0 {
        return f32::NAN;
    }
    let inward = inward_world.normalize_or(Vec3::Y);
    let mut reach = f32::NEG_INFINITY;
    for (p, r, _) in hand.samples() {
        let rel = hand_pos_world + hand_rot_world * p - entry_pos_world;
        let along = rel.dot(inward);
        if (rel - inward * along).length() <= ENTRY_LATERAL_EXTENT_M + r {
            reach = reach.max(along + r);
        }
    }
    -reach
}
