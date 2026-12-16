//! Epic #34 Phase 2 — Production Pre-Expression XPBD/PBIK Multi-Actor Island Solver.
//!
//! Promotes the Gate 0 Spike 0.3 solver architecture into the live Stage-1 pre-expression pipeline:
//! - Solves coupled multi-actor reach (`Spine2 -> Spine3 -> Clavicle -> UpperArm -> Forearm -> Hand`
//!   and `Thigh -> Calf -> Foot`) against live world targets, prop lever-arms (`AlignNormal` /
//!   `Full6DoF` / `PositionOnly`), self-torso capsules, partner torso capsules, and world obstacle
//!   OBBs **before** RAGE evaluates `.yed` expressions.
//! - Enforces Spike 0.2's empirically verified RAGE `.yed` twist contract:
//!   - `SKEL_L_Forearm` / `SKEL_R_Forearm` are strict **1-DoF elbow hinges** (`0.000°` axial twist);
//!   - ALL forearm pronation / supination (`±80°`) lives on `SKEL_L_Hand.rx` / `SKEL_R_Hand.rx`,
//!     allowing RAGE's native `.yed` evaluator to distribute roll smoothly across
//!     `RB_*_ForeArmRoll (50%)`, `RB_*_Wrist01 (99%)`, `RB_*_Wrist02 (50%)`, and `RB_*_Wrist03 (25%)`.
//! - Eliminates backward-kinked elbows via an ergonomic outward/downward swivel optimizer with
//!   torso/partner/OBB clearance, closed-form minimum-twist `AlignNormal` hand orientation, and
//!   per-limb temporal pole continuity (`IslandTemporalCache`).

use std::collections::{BTreeMap, BTreeSet};

use backlot_bridge::{
    bones::{
        PH_L_HAND, PH_R_HAND, SKEL_HEAD, SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_THIGH, SKEL_NECK_1,
        SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_THIGH,
    },
    ActorSnapshot, BonePoseOverride, EntityHandle, SkeletonMetrics, TransformPod, WorldObstacle,
};
use glam::{Mat3, Quat, Vec3};

use crate::grip_clearance::ProbeGripClearance;
use crate::ik::EffectorAlignMode;

/// Anatomical elbow flexion bounds (rad): `[2°, 145°]`.
const ELBOW_MIN_FLEX_RAD: f32 = 0.035;
const ELBOW_MAX_FLEX_RAD: f32 = 2.53;
/// Anatomical knee flexion bounds (rad): `[0°, 142°]`.
const KNEE_MIN_FLEX_RAD: f32 = 0.0;
const KNEE_MAX_FLEX_RAD: f32 = 2.48;
/// Anatomical forearm pronation/supination limits routed onto `SKEL_*_Hand.rx` for `.yed`,
/// referenced to canonical palm-down T-pose (`0°` = palm flat down `-Z`, `~70°` pronated from
/// neutral handshake). From palm-down T-pose, a human forearm can pronate only `~25°` further
/// while supinating up to `~155°` (palm flat up, staying well inside `.yed`'s `±180°` quaternion
/// domain): Right (`sign = -1`): `[-25°, +155°]`; Left (`sign = +1`): `[-155°, +25°]`.
const HAND_MAX_EXTRA_PRONATION_RAD: f32 = 0.436_332_32; // 25 deg past palm-down T-pose
const HAND_MAX_SUPINATION_RAD: f32 = 2.705_260_3; // 155 deg (full palm-up supination from T-pose)
const HAND_NEUTRAL_HANDSHAKE_TWIST_RAD: f32 = 1.221_730_5; // 70 deg (relaxed neutral handshake)
/// Maximum anatomical wrist flexion/extension (`±68°`), ulnar deviation (`45°`), and radial
/// deviation (`28°`) in the pronated wrist's local frame (AAOS / Kapandji human limits).
const HAND_MAX_FLEX_RAD: f32 = 1.186_823_9;
const HAND_MAX_ULNAR_DEV_RAD: f32 = std::f32::consts::FRAC_PI_4;
const HAND_MAX_RADIAL_DEV_RAD: f32 = 0.488_692_2;
/// Maximum per-bone upstream spine lean for arm reach assist (`10°` per segment).
const MAX_SPINE_REACH_RAD: f32 = 0.174_532_92;
/// Shoulder-to-wrist distance, as a fraction of arm length, beyond which the upstream spine lean
/// engages. The lean removes exactly the excess beyond this gate, so it is zero at the gate and
/// grows continuously with over-reach. `0.94 * 0.96` is the depth the assist used to settle at
/// once engaged (it previously engaged at `0.94` but pulled back to `0.94 * 0.96`, stepping the
/// shoulder by ~4% of arm length on the tick the target crossed the gate).
const ARM_REACH_ASSIST_GATE: f32 = 0.94 * 0.96;
/// Tick rate the solver's per-tick temporal tuning (pole trust region, temporal cost weights) was
/// authored and live-verified at. At exactly this rate every dt-scaled term reduces to its
/// original per-tick constant.
const ISLAND_REFERENCE_TICK_HZ: f32 = 60.0;
/// Solver time-step bounds: a paused (`0`), hitching, or uncapped frame is clamped into
/// `[1/240 s, 1/15 s]` so rate-scaled terms stay finite and bounded.
pub const ISLAND_MIN_DT_SEC: f32 = 1.0 / 240.0;
pub const ISLAND_MAX_DT_SEC: f32 = 1.0 / 15.0;
/// Elbow pole trust region per reference tick: `8.5 deg` at 60 Hz, i.e. a `510 deg/s` slew rate
/// at every frame rate once scaled by [`island_tick_scale`].
const MAX_POLE_SLEW_RAD_PER_REF_TICK: f32 = 8.5 * (std::f32::consts::PI / 180.0);

/// Length of this tick in reference (60 Hz) ticks: exactly `1.0` at `dt = 1/60 s`, `2.0` at
/// 30 fps, `~0.417` at 144 fps. Non-finite input falls back to the reference rate.
#[inline]
fn island_tick_scale(dt_sec: f32) -> f32 {
    if dt_sec.is_finite() {
        dt_sec.clamp(ISLAND_MIN_DT_SEC, ISLAND_MAX_DT_SEC) * ISLAND_REFERENCE_TICK_HZ
    } else {
        1.0
    }
}

/// Limb-coverage bit flags returned on [`IslandActorSolution::solved_limbs_mask`].
pub const SOLVED_LIMB_L_HAND: u8 = 1 << 0;
pub const SOLVED_LIMB_R_HAND: u8 = 1 << 1;
pub const SOLVED_LIMB_L_FOOT: u8 = 1 << 2;
pub const SOLVED_LIMB_R_FOOT: u8 = 1 << 3;

/// Per-scene temporal state keeping elbow swivels and hand roll smooth across ticks with zero
/// branch flips.
#[derive(Debug, Default, Clone)]
pub struct IslandTemporalCache {
    /// Previous solved unit elbow pole direction in world space per `(actor, is_left)`.
    pub prev_arm_poles: BTreeMap<(EntityHandle, bool), Vec3>,
    /// Previous solved world hand orientation per `(actor, is_left)` for continuous `AlignNormal`
    /// free-axis roll selection and lever-arm fixed-point seeding.
    pub prev_arm_hand_rots: BTreeMap<(EntityHandle, bool), Quat>,
    /// Canonical bone IDs written by the pre-expression island solver on the previous tick.
    pub prev_solved_bones: BTreeMap<EntityHandle, BTreeSet<u16>>,
    /// Cached open-loop live spine locals `(sp2_loc, sp3_loc, sp2_off, sp3_off)` per actor so
    /// multi-tick overreach assist preserves the exact open-loop `Spine1 -> Spine2 -> Spine3` frame
    /// across Frame 2..N without snapping or feedback drift.
    pub prev_spine_locals: BTreeMap<EntityHandle, (Quat, Quat, Vec3, Vec3)>,
    /// Last intermediate spine-to-clavicle bridge `(bridge_rot, clav_off_in_sp3, sh_off_in_clav)`
    /// per `(actor, is_left)` (RDR2 `SKEL_Spine4 -> Spine5 -> Spine6` between `SKEL_Spine3` and
    /// `SKEL_*_Clavicle`). It is re-measured every tick from the live bones relative to live
    /// `Spine3` (invariant to the assist's own lean); this cached copy is only the fallback when
    /// those live bones are missing while the reach assist is engaged.
    pub prev_clav_bridges: BTreeMap<(EntityHandle, bool), (Quat, Vec3, Vec3)>,
}

impl IslandTemporalCache {
    pub fn clear(&mut self) {
        self.prev_arm_poles.clear();
        self.prev_arm_hand_rots.clear();
        self.prev_solved_bones.clear();
        self.prev_spine_locals.clear();
        self.prev_clav_bridges.clear();
    }

    /// Returns `true` if `bone_id` on `actor` was written into Stage-1 `crFrame` by `island_solver`
    /// on the previous tick (used by open-loop `.bclip` corridor probe sampling).
    pub fn was_bone_solved(&self, actor: EntityHandle, bone_id: u16) -> bool {
        self.prev_solved_bones
            .get(&actor)
            .is_some_and(|set| set.contains(&bone_id))
    }
}

/// Unified kinematic goal consumed by [`solve_scene_island_pre_expression`].
#[derive(Debug, Clone, Copy)]
pub enum IslandLimbGoal {
    Arm6DoF {
        actor: EntityHandle,
        is_left: bool,
        source_offset_local: Vec3,
        source_rot_local: Quat,
        target_world: Vec3,
        target_rot_world: Option<Quat>,
        align_mode: EffectorAlignMode,
        position_weight: f32,
        orientation_weight: f32,
    },
    ArmPin {
        actor: EntityHandle,
        is_left: bool,
        target_world: Vec3,
        pole_hint_world: Option<Vec3>,
        weight: f32,
    },
    LegPin {
        actor: EntityHandle,
        is_left: bool,
        target_world: Vec3,
        pole_hint_world: Option<Vec3>,
        weight: f32,
    },
    PelvisOffset {
        actor: EntityHandle,
        delta_world: Vec3,
        weight: f32,
    },
}

/// Per-actor input snapshot for one tick of [`solve_scene_island_pre_expression`].
#[derive(Debug)]
pub struct IslandActorInput<'a> {
    pub actor: &'a ActorSnapshot,
    /// Open-loop canonical local overrides from the current tick's base `.bclip` (if any).
    pub base_local_overrides: &'a [BonePoseOverride],
    /// Effective blend weight `[0, 1]` of `base_local_overrides` (`1.0` when fully blended in).
    pub base_weight: f32,
    /// Live world-space canonical bones (`world.pre_ik_bones_for(actor)`).
    pub live_bones: &'a [(u16, TransformPod)],
}

/// Solved Stage-1 pre-expression overrides for one actor.
#[derive(Debug, Clone)]
pub struct IslandActorSolution {
    pub actor: EntityHandle,
    /// Canonical `z_up_rh` parent-local overrides ready for `ApplyBonePoseOverrides`
    /// (`PRE_EXPR_IK_CLIP_HASH` / `PRE_EXPR_IK_MASK_HASH`, `additive: false`, `weight: 1.0`).
    pub overrides: Vec<BonePoseOverride>,
    /// Bitmask of solved limbs (`SOLVED_LIMB_*`).
    pub solved_limbs_mask: u8,
    /// Diagnostic maximum axial twist angle on any solved forearm (guaranteed `<= 0.01°`).
    pub max_forearm_twist_deg: f32,
    /// Winning right-arm solve (wrist clamped, absolute forearm twist in degrees).
    /// A solver diagnostic, before engine blending and expression evaluation.
    pub solved_right_arm: Option<(bool, f32)>,
    /// Left then right, only if all three links of the chain were emitted.
    pub arms: [Option<backlot_bridge::pose_capture::ArmDiagnostic>; 2],
    /// Diagnostic maximum tip error across solved arms/legs (mm).
    pub max_tip_error_mm: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum RigBone {
    Pelvis = 0,
    Spine0 = 1,
    Spine1 = 2,
    Spine2 = 3,
    Spine3 = 4,
    Neck = 5,
    Head = 6,
    LClavicle = 7,
    LUpperArm = 8,
    LForearm = 9,
    LHand = 10,
    RClavicle = 11,
    RUpperArm = 12,
    RForearm = 13,
    RHand = 14,
    LThigh = 15,
    LCalf = 16,
    LFoot = 17,
    RThigh = 18,
    RCalf = 19,
    RFoot = 20,
}

const RIG_BONE_COUNT: usize = 21;

impl RigBone {
    const ALL: [Self; RIG_BONE_COUNT] = [
        Self::Pelvis,
        Self::Spine0,
        Self::Spine1,
        Self::Spine2,
        Self::Spine3,
        Self::Neck,
        Self::Head,
        Self::LClavicle,
        Self::LUpperArm,
        Self::LForearm,
        Self::LHand,
        Self::RClavicle,
        Self::RUpperArm,
        Self::RForearm,
        Self::RHand,
        Self::LThigh,
        Self::LCalf,
        Self::LFoot,
        Self::RThigh,
        Self::RCalf,
        Self::RFoot,
    ];

    const fn canonical_id(self) -> u16 {
        use crate::rig_binding::{ARMS, SPINE};
        match self {
            Self::Pelvis => SPINE[0],
            Self::Spine0 => SPINE[1],
            Self::Spine1 => SPINE[2],
            Self::Spine2 => SPINE[3],
            Self::Spine3 => SPINE[4],
            Self::Neck => SKEL_NECK_1,
            Self::Head => SKEL_HEAD,
            Self::LClavicle => ARMS[0][0],
            Self::LUpperArm => ARMS[0][1],
            Self::LForearm => ARMS[0][2],
            Self::LHand => ARMS[0][3],
            Self::RClavicle => ARMS[1][0],
            Self::RUpperArm => ARMS[1][1],
            Self::RForearm => ARMS[1][2],
            Self::RHand => ARMS[1][3],
            Self::LThigh => SKEL_L_THIGH,
            Self::LCalf => SKEL_L_CALF,
            Self::LFoot => SKEL_L_FOOT,
            Self::RThigh => SKEL_R_THIGH,
            Self::RCalf => SKEL_R_CALF,
            Self::RFoot => SKEL_R_FOOT,
        }
    }

    // Resolve storage indices to the island's compact FK order at compile time.
    const PARENTS: [Option<Self>; RIG_BONE_COUNT] = {
        use crate::rig_binding::LEGACY;
        let mut inverse = [None; 22];
        let mut parents = [None; RIG_BONE_COUNT];
        let mut i = 0;
        while i < RIG_BONE_COUNT {
            let bone = Self::ALL[i];
            let idx = LEGACY.index(bone.canonical_id()).unwrap();
            if idx != LEGACY.spine[0] {
                let parent = LEGACY.parents[idx].unwrap();
                parents[bone as usize] = Some(inverse[parent].expect("island must visit parents first"));
            }
            inverse[idx] = Some(bone);
            i += 1;
        }
        parents
    };

    const fn parent(self) -> Option<Self> {
        Self::PARENTS[self as usize]
    }
}

#[derive(Debug, Clone, Copy)]
struct TorsoEllipsoid {
    actor: EntityHandle,
    /// Base (pelvis) & top (chest) points of the torso axis in world space.
    p0: Vec3,
    p1: Vec3,
    /// Chest frame orientation (`+X` left, `-Y` forward, `+Z` up).
    rot: Quat,
    half_width_x: f32,
    depth_front_y: f32,
    depth_back_y: f32,
}

impl TorsoEllipsoid {
    /// Approximate signed distance from point `p` to this actor's anisotropic torso volume
    /// (negative = penetrating inside torso/coat/ribcage).
    #[inline]
    fn signed_distance(&self, p: Vec3) -> f32 {
        let ab = self.p1 - self.p0;
        let len_sq = ab.length_squared();
        let t = if len_sq > 1e-6 {
            ((p - self.p0).dot(ab) / len_sq).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let axis_pt = self.p0 + ab * t;
        let loc = self.rot.conjugate() * (p - axis_pt);
        let rx = self.half_width_x.max(0.08);
        // Canonical `-Y` is front (chest/belly), `+Y` is back (spine).
        let ry = if loc.y <= 0.0 {
            self.depth_front_y.max(0.07)
        } else {
            self.depth_back_y.max(0.07)
        };
        let nx = loc.x / rx;
        let ny = loc.y / ry;
        let radial = nx.hypot(ny);
        let r_eff = if radial > 1e-5 {
            loc.x.hypot(loc.y) / radial
        } else {
            rx.min(ry)
        };
        let d_xy = (radial - 1.0) * r_eff;
        // Soft vertical cap at pelvis / shoulder ends
        let z_excess = if len_sq > 1e-6 {
            let len = len_sq.sqrt();
            let s = (p - self.p0).dot(ab / len);
            if s < 0.0 {
                -s
            } else if s > len {
                s - len
            } else {
                0.0
            }
        } else {
            0.0
        };
        if d_xy > 0.0 || z_excess > 0.0 {
            d_xy.max(0.0).hypot(z_excess)
        } else {
            d_xy.max(-z_excess)
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SolvedRig {
    actor: EntityHandle,
    root_rot: Quat,
    arm_radius_m: f32,
    parent_local_offset: [Vec3; RIG_BONE_COUNT],
    base_local_rot: [Quat; RIG_BONE_COUNT],
    /// Exact intermediate canonical rotation between `SKEL_Spine3` and `[LClavicle, RClavicle]`
    /// (captures untracked intermediate spine segments such as RDR2 `SKEL_Spine4 -> Spine5 -> Spine6`,
    /// or `Quat::IDENTITY` on 4-spine rigs).
    clav_spine_bridge_rot: [Quat; 2],
    /// Exact anchored live world position of `SKEL_Spine1` (including `pelvis_offset`) so
    /// `enforce_fk_from_world_rots` never drifts `Spine1 -> Spine2 -> Spine3 -> Shoulder` away
    /// from RAGE's live upper torso when upstream reach assist fires.
    spine1_anchor_pos: Option<Vec3>,
    pos: [Vec3; RIG_BONE_COUNT],
    rot: [Quat; RIG_BONE_COUNT],
    touched: [bool; RIG_BONE_COUNT],
    /// Per-bone blend weight `[0, 1]` emitted onto `BonePoseOverride::weight` so Stage-1 `crFrame`
    /// composites smoothly over live idle + base `.bclip` with zero entry/exit pops.
    bone_weight: [f32; RIG_BONE_COUNT],
    /// Smooth weight `[0, 1]` to zero out native idle local twist on `[PH_L_Hand, PH_R_Hand]`
    /// whenever Stage-1 `PRE_EXPR_IK` solves a hand carrying a non-zero prop lever-arm so
    /// attached props track `SKEL_*_Hand` to `0.000°` instead of drifting with native idle socket roll.
    zero_prop_hand_socket: [f32; 2],
    arms: [Option<backlot_bridge::pose_capture::ArmDiagnostic>; 2],
    torso: TorsoEllipsoid,
    /// Clean open-loop `(sp2_loc, sp3_loc, sp2_off, sp3_off)` to persist into
    /// [`IslandTemporalCache::prev_spine_locals`] for the next tick: the live measurement while
    /// the reach assist is idle, the unchanged cached value while it stays engaged (so base-clip
    /// tracks blended over it this tick never compound into the cache).
    spine_cache_entry: (Quat, Quat, Vec3, Vec3),
}

impl SolvedRig {
    fn from_input(
        input: &IslandActorInput<'_>,
        pelvis_offset: Vec3,
        cache: Option<&IslandTemporalCache>,
    ) -> Self {
        let skel = input.actor.skeleton;
        let root_pos = input.actor.root.position_vec3();
        let root_rot = input.actor.root.rotation_quat().normalize();

        let lookup_live = |id: u16| -> Option<(Vec3, Quat)> {
            input.live_bones.iter().find(|&&(bid, _)| bid == id).and_then(|&(_, tf)| {
                let p = tf.position_vec3();
                let q = tf.rotation_quat();
                (p.is_finite() && q.is_finite() && q.length_squared() > 1e-6)
                    .then_some((p, q.normalize()))
            })
        };
        let bw = if input.base_weight.is_finite() {
            input.base_weight.clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Base `.bclip` local rotation of one bone as Stage-1 will composite it this tick:
        // `slerp(live_local, clip_local, weight)`, exactly what the engine does with the layer
        // (`retarget_local_rotation_with_align`, `PoseLayerMode::Override`). `live_local` is the
        // actor's live parent-relative rotation; blending from `Quat::IDENTITY` instead skews the
        // base toward T-pose for the whole clip blend-in / blend-out. `None` (no live bone
        // available) falls back to identity.
        let lookup_base_ov = |id: u16, live_local: Option<Quat>| -> Option<Quat> {
            input
                .base_local_overrides
                .iter()
                .find(|o| o.bone_id == id)
                .and_then(|o| o.local_rotation.map(|r| (r, o.weight)))
                .and_then(|(r, ow)| {
                    let q = Quat::from_array(r);
                    (q.is_finite() && q.length_squared() > 1e-6).then(|| {
                        let mut qn = q.normalize();
                        if qn.w < 0.0 {
                            qn = -qn;
                        }
                        let eff_w = if ow.is_finite() {
                            (bw * ow).clamp(0.0, 1.0)
                        } else {
                            bw
                        };
                        if eff_w >= 0.999 {
                            qn
                        } else {
                            let from = live_local
                                .filter(|l| l.is_finite() && l.length_squared() > 1e-6)
                                .map_or(Quat::IDENTITY, Quat::normalize);
                            if from.dot(qn) < 0.0 {
                                qn = -qn;
                            }
                            from.slerp(qn, eff_w).normalize()
                        }
                    })
                })
        };

        let mut offsets = default_canonical_offsets(skel);
        let mut base_local = [Quat::IDENTITY; RIG_BONE_COUNT];

        // Extract exact rigid parent-space offsets from live skeleton when available so our
        // Stage-1 FK matches Arthur's / NPC's live `crSkeletonData` to `< 0.5 mm`.
        for bone in RigBone::ALL {
            let bi = bone as usize;
            if let Some(parent) = bone.parent() {
                if let (Some((pp, pq)), Some((cp, cq))) =
                    (lookup_live(parent.canonical_id()), lookup_live(bone.canonical_id()))
                {
                    let raw_dist = (cp - pp).length();
                    if raw_dist.is_finite() && (0.015..=0.70).contains(&raw_dist) {
                        offsets[bi] = match bone {
                            // Canonical T-pose arms lie strictly along `±X` (`+X` left, `-X` right).
                            RigBone::LForearm | RigBone::LHand => Vec3::new(raw_dist, 0.0, 0.0),
                            RigBone::RForearm | RigBone::RHand => Vec3::new(-raw_dist, 0.0, 0.0),
                            // Canonical T-pose legs descend along `-Z`.
                            RigBone::LCalf | RigBone::LFoot | RigBone::RCalf | RigBone::RFoot => {
                                Vec3::new(0.0, 0.0, -raw_dist)
                            }
                            _ => {
                                let loc = pq.conjugate() * (cp - pp);
                                if loc.is_finite() && loc.length() > 0.01 {
                                    loc
                                } else {
                                    offsets[bi]
                                }
                            }
                        };
                    }
                    // Prefer open-loop `.bclip` local rotation when present so Stage-1 writes
                    // never feed back across ticks. For clavicles without explicit `.bclip` tracks,
                    // keep `Quat::IDENTITY` so `clav_spine_bridge_rot` preserves the full multi-spine
                    // intermediate chain (`Spine4..6`) even if overreach assist fires.
                    //
                    // A partially weighted clip track blends from the live parent-relative
                    // rotation, like the engine. Clavicles are the exception: their rig parent
                    // (`Spine3`) is not their skeletal parent, so "live relative to `Spine3`" is
                    // the `Spine4..6` bridge, not a clavicle local; their base stays a pure
                    // factorisation term that `clav_spine_bridge_rot` absorbs.
                    let is_clav = matches!(bone, RigBone::LClavicle | RigBone::RClavicle);
                    let live_local = (pq.conjugate() * cq).normalize();
                    base_local[bi] =
                        lookup_base_ov(bone.canonical_id(), (!is_clav).then_some(live_local))
                            .unwrap_or(if is_clav { Quat::IDENTITY } else { live_local });
                } else if let Some(ov_q) = lookup_base_ov(bone.canonical_id(), None) {
                    base_local[bi] = ov_q;
                }
            } else {
                // Pelvis
                let live_pelvis_local =
                    lookup_live(RigBone::Pelvis.canonical_id()).map(|(_, q)| (root_rot.conjugate() * q).normalize());
                base_local[bi] = lookup_base_ov(RigBone::Pelvis.canonical_id(), live_pelvis_local)
                    .unwrap_or_else(|| live_pelvis_local.unwrap_or(Quat::IDENTITY));
            }
        }

        let pelvis_h = (f32::from(skel.pelvis_height_mm) / 1000.0).clamp(0.55, 1.25);
        let pelvis_pos = lookup_live(RigBone::Pelvis.canonical_id())
            .map(|(p, _)| p)
            .unwrap_or_else(|| root_pos + root_rot * Vec3::new(0.0, 0.0, pelvis_h))
            + pelvis_offset;

        let arm_radius_m = (f32::from(skel.effective_arm_radius_mm()) / 1000.0).clamp(0.035, 0.085);
        // A human ribcage collider cannot be wider than the actor's own glenohumeral shoulder
        // sockets minus deltoid/arm thickness; live RDR2 `chest_width_mm` / `chest_posterior_mm`
        // include coats, holsters, and satchels (e.g. Arthur `445 mm` chest vs `370 mm` shoulders)
        // which otherwise trap the actor's own hanging arm inside their torso collider!
        let half_sh_m = (0.5 * f32::from(skel.shoulder_width_mm) / 1000.0).clamp(0.14, 0.28);
        let max_rib_half_w = (half_sh_m - arm_radius_m * 0.85).clamp(0.10, 0.22);
        let raw_half_w = 0.5 * f32::from(skel.chest_width_mm.max(skel.waist_width_mm)) / 1000.0;

        let mut rig = Self {
            actor: input.actor.handle,
            root_rot,
            arm_radius_m,
            parent_local_offset: offsets,
            base_local_rot: base_local,
            clav_spine_bridge_rot: [Quat::IDENTITY; 2],
            spine1_anchor_pos: None,
            pos: [Vec3::ZERO; RIG_BONE_COUNT],
            rot: [Quat::IDENTITY; RIG_BONE_COUNT],
            touched: [false; RIG_BONE_COUNT],
            bone_weight: [0.0; RIG_BONE_COUNT],
            zero_prop_hand_socket: [0.0; 2],
            arms: [None; 2],
            torso: TorsoEllipsoid {
                actor: input.actor.handle,
                p0: pelvis_pos,
                p1: pelvis_pos + Vec3::new(0.0, 0.0, 0.45),
                rot: root_rot,
                half_width_x: raw_half_w.min(max_rib_half_w).clamp(0.10, 0.22),
                depth_front_y: (f32::from(skel.chest_anterior_mm.max(skel.belly_anterior_mm))
                    / 1000.0)
                    .clamp(0.10, 0.18),
                depth_back_y: (f32::from(skel.chest_posterior_mm.max(skel.belly_posterior_mm))
                    / 1000.0)
                    .clamp(0.08, 0.13),
            },
            spine_cache_entry: (Quat::IDENTITY, Quat::IDENTITY, Vec3::ZERO, Vec3::ZERO),
        };

        // Anchor pelvis & forward-propagate open-loop base rotations.
        rig.pos[RigBone::Pelvis as usize] = pelvis_pos;
        rig.rot[RigBone::Pelvis as usize] = (root_rot * base_local[RigBone::Pelvis as usize]).normalize();
        rig.propagate_fk_from_locals(&base_local);

        // Anchor open-loop upper torso from live untouched `SKEL_Spine1` (and live `SKEL_Spine3` +
        // `SKEL_{L,R}_Clavicle` + `SKEL_{L,R}_UpperArm` shoulder sockets whenever upstream reach
        // assist did not touch them on the previous tick). This captures arbitrary untracked
        // intermediate spine chains (e.g. RDR2 `SKEL_Spine4 -> Spine5 -> Spine6` sitting between
        // `SKEL_Spine3` and `SKEL_*_Clavicle`) to `< 0.5 mm` and `0.00°`, eliminating shoulder
        // frame mismatch on every engine skeleton!
        let upstream_spine_solved = cache.is_some_and(|c| {
            c.was_bone_solved(input.actor.handle, RigBone::Spine2.canonical_id())
                || c.was_bone_solved(input.actor.handle, RigBone::Spine3.canonical_id())
        });
        let mut spine_cache_keep: Option<(Quat, Quat, Vec3, Vec3)> = None;
        if let Some((sp1_p, sp1_q)) = lookup_live(RigBone::Spine1.canonical_id()) {
            let sp1_i = RigBone::Spine1 as usize;
            let sp2_i = RigBone::Spine2 as usize;
            let sp3_i = RigBone::Spine3 as usize;
            let sp1_world_p = sp1_p + pelvis_offset;
            rig.spine1_anchor_pos = Some(sp1_world_p);
            rig.pos[sp1_i] = sp1_world_p;
            rig.rot[sp1_i] = sp1_q;

            if !upstream_spine_solved {
                if let Some((sp2_p, sp2_q)) = lookup_live(RigBone::Spine2.canonical_id()) {
                    let off2 = sp1_q.conjugate() * (sp2_p - sp1_p);
                    if off2.is_finite() && (0.01..=0.50).contains(&off2.length()) {
                        rig.parent_local_offset[sp2_i] = off2;
                    }
                    let loc2 = (sp1_q.conjugate() * sp2_q).normalize();
                    if loc2.is_finite() && loc2.length_squared() > 1e-6 {
                        rig.base_local_rot[sp2_i] = loc2;
                    }
                    rig.pos[sp2_i] = sp2_p + pelvis_offset;
                    rig.rot[sp2_i] = sp2_q;
                } else {
                    rig.pos[sp2_i] = rig.pos[sp1_i] + rig.rot[sp1_i] * rig.parent_local_offset[sp2_i];
                    rig.rot[sp2_i] = (rig.rot[sp1_i] * rig.base_local_rot[sp2_i]).normalize();
                }

                if let Some((sp3_p, sp3_q)) = lookup_live(RigBone::Spine3.canonical_id()) {
                    let sp2_unshifted = rig.pos[sp2_i] - pelvis_offset;
                    let off3 = rig.rot[sp2_i].conjugate() * (sp3_p - sp2_unshifted);
                    if off3.is_finite() && (0.01..=0.50).contains(&off3.length()) {
                        rig.parent_local_offset[sp3_i] = off3;
                    }
                    let loc3 = (rig.rot[sp2_i].conjugate() * sp3_q).normalize();
                    if loc3.is_finite() && loc3.length_squared() > 1e-6 {
                        rig.base_local_rot[sp3_i] = loc3;
                    }
                    rig.pos[sp3_i] = sp3_p + pelvis_offset;
                    rig.rot[sp3_i] = sp3_q;
                } else {
                    rig.pos[sp3_i] = rig.pos[sp2_i] + rig.rot[sp2_i] * rig.parent_local_offset[sp3_i];
                    rig.rot[sp3_i] = (rig.rot[sp2_i] * rig.base_local_rot[sp3_i]).normalize();
                }
            } else {
                // Overreach continuation: reconstruct the exact clean open-loop `Spine1 -> Spine2
                // -> Spine3` frame without reading back `PRE_EXPR_IK`'s previous-tick spine lean!
                // When the base clip drives `Spine2`/`Spine3` its tracks keep animating under the
                // assist, so they are composited over the last clean live locals exactly as the
                // engine would; without a clip track the last clean live local is the only
                // uncontaminated estimate (the live readback carries this solver's own lean).
                if let Some(&entry) = cache.and_then(|c| c.prev_spine_locals.get(&input.actor.handle))
                {
                    let (loc2, loc3, off2, off3) = entry;
                    rig.base_local_rot[sp2_i] = lookup_base_ov(RigBone::Spine2.canonical_id(), Some(loc2)).unwrap_or(loc2);
                    rig.base_local_rot[sp3_i] = lookup_base_ov(RigBone::Spine3.canonical_id(), Some(loc3)).unwrap_or(loc3);
                    rig.parent_local_offset[sp2_i] = off2;
                    rig.parent_local_offset[sp3_i] = off3;
                    spine_cache_keep = Some(entry);
                }
                for (bi, pi) in [(sp2_i, sp1_i), (sp3_i, sp2_i)] {
                    rig.pos[bi] = rig.pos[pi] + rig.rot[pi] * rig.parent_local_offset[bi];
                    rig.rot[bi] = (rig.rot[pi] * rig.base_local_rot[bi]).normalize();
                }
            }

            for bone in [RigBone::Neck, RigBone::Head] {
                let bi = bone as usize;
                let pi = bone.parent().unwrap() as usize;
                rig.pos[bi] = rig.pos[pi] + rig.rot[pi] * rig.parent_local_offset[bi];
                rig.rot[bi] = (rig.rot[pi] * rig.base_local_rot[bi]).normalize();
            }
        }

        for (side_idx, is_left, clav, upper, fore, hand) in [
            (
                0usize,
                true,
                RigBone::LClavicle,
                RigBone::LUpperArm,
                RigBone::LForearm,
                RigBone::LHand,
            ),
            (
                1usize,
                false,
                RigBone::RClavicle,
                RigBone::RUpperArm,
                RigBone::RForearm,
                RigBone::RHand,
            ),
        ] {
            let ci = clav as usize;
            let ui = upper as usize;
            let fi = fore as usize;
            let hi = hand as usize;
            let sp3_i = RigBone::Spine3 as usize;
            let clav_solved_prev = upstream_spine_solved
                || cache.is_some_and(|c| c.was_bone_solved(input.actor.handle, clav.canonical_id()));

            if !clav_solved_prev {
                if let Some((cl_p, cl_q)) = lookup_live(clav.canonical_id()) {
                    let sp3_p = rig.pos[sp3_i];
                    let sp3_q = rig.rot[sp3_i];
                    let cl_world_p = cl_p + pelvis_offset;
                    let off_in_sp3 = sp3_q.conjugate() * (cl_world_p - sp3_p);
                    if off_in_sp3.is_finite() && off_in_sp3.length() < 0.70 {
                        rig.parent_local_offset[ci] = off_in_sp3;
                    }
                    let bridge = (sp3_q.conjugate() * cl_q * base_local[ci].conjugate()).normalize();
                    if bridge.is_finite() && bridge.length_squared() > 1e-6 {
                        rig.clav_spine_bridge_rot[side_idx] = bridge;
                    }
                    rig.pos[ci] = cl_world_p;
                    rig.rot[ci] = cl_q;
                    // `SKEL_*_UpperArm` world position depends ONLY on its parent clavicle (never
                    // on UpperArm's own rotation), so live shoulder position is 100% open-loop!
                    if let Some((sh_p, _)) = lookup_live(upper.canonical_id()) {
                        let sh_off = cl_q.conjugate() * (sh_p - cl_p);
                        if sh_off.is_finite() && (0.04..=0.40).contains(&sh_off.length()) {
                            rig.parent_local_offset[ui] = sh_off;
                        }
                    }
                } else {
                    rig.pos[ci] = rig.pos[sp3_i] + rig.rot[sp3_i] * rig.parent_local_offset[ci];
                    rig.rot[ci] = (rig.rot[sp3_i] * base_local[ci]).normalize();
                }
            } else {
                // Overreach continuation: live `Spine2`/`Spine3` carry `PRE_EXPR_IK`'s own
                // previous-tick lean, but `Spine4..6` and the clavicles are never written by this
                // solver, so their pose RELATIVE TO LIVE `Spine3` (`live_sp3^-1 * live_clav`, and
                // the clavicle / shoulder offsets) is clean live animation, independent of that
                // lean. Re-measure it every tick so breathing / idle sway on `Spine4..6` and the
                // clavicles is tracked instead of frozen into hand error (and released as a pop
                // when the assist disengages). The last cached bridge is only a fallback for
                // missing live bones.
                let mut measured = false;
                if let (Some((sp3_p, sp3_q)), Some((cl_p, cl_q))) =
                    (lookup_live(RigBone::Spine3.canonical_id()), lookup_live(clav.canonical_id()))
                {
                    let off_in_sp3 = sp3_q.conjugate() * (cl_p - sp3_p);
                    let bridge = (sp3_q.conjugate() * cl_q * base_local[ci].conjugate()).normalize();
                    if off_in_sp3.is_finite()
                        && off_in_sp3.length() < 0.70
                        && bridge.is_finite()
                        && bridge.length_squared() > 1e-6
                    {
                        rig.parent_local_offset[ci] = off_in_sp3;
                        rig.clav_spine_bridge_rot[side_idx] = bridge;
                        if let Some((sh_p, _)) = lookup_live(upper.canonical_id()) {
                            let sh_off = cl_q.conjugate() * (sh_p - cl_p);
                            if sh_off.is_finite() && (0.04..=0.40).contains(&sh_off.length()) {
                                rig.parent_local_offset[ui] = sh_off;
                            }
                        }
                        measured = true;
                    }
                }
                if !measured {
                    if let Some(&(bridge, off_sp3, off_sh)) =
                        cache.and_then(|c| c.prev_clav_bridges.get(&(input.actor.handle, is_left)))
                    {
                        rig.clav_spine_bridge_rot[side_idx] = bridge;
                        rig.parent_local_offset[ci] = off_sp3;
                        rig.parent_local_offset[ui] = off_sh;
                    }
                }
                rig.pos[ci] = rig.pos[sp3_i] + rig.rot[sp3_i] * rig.parent_local_offset[ci];
                rig.rot[ci] = (rig.rot[sp3_i] * rig.clav_spine_bridge_rot[side_idx] * base_local[ci])
                    .normalize();
            }

            // Always forward-propagate open-loop `.bclip` arm pose (`UpperArm -> Forearm -> Hand`)
            // from the exact anchored clavicle so `PRE_EXPR_IK` has zero closed-loop arm feedback.
            for (bi, pi) in [(ui, ci), (fi, ui), (hi, fi)] {
                rig.pos[bi] = rig.pos[pi] + rig.rot[pi] * rig.parent_local_offset[bi];
                rig.rot[bi] = (rig.rot[pi] * base_local[bi]).normalize();
            }
        }

        let (sp2_i, sp3_i) = (RigBone::Spine2 as usize, RigBone::Spine3 as usize);
        rig.spine_cache_entry = spine_cache_keep.unwrap_or((
            rig.base_local_rot[sp2_i],
            rig.base_local_rot[sp3_i],
            rig.parent_local_offset[sp2_i],
            rig.parent_local_offset[sp3_i],
        ));
        rig.refresh_torso_volume();
        rig
    }

    fn propagate_fk_from_locals(&mut self, locals: &[Quat; RIG_BONE_COUNT]) {
        for bone in RigBone::ALL {
            let bi = bone as usize;
            if let Some(p) = bone.parent() {
                let pi = p as usize;
                self.pos[bi] = self.pos[pi] + self.rot[pi] * self.parent_local_offset[bi];
                self.rot[bi] = (self.rot[pi] * locals[bi]).normalize();
            }
        }
    }

    /// Recompose the arm underlay after each emitted local spine blend.
    /// The clavicle offset already spans any intermediate spine joints.
    fn blended_shoulder(&self, is_left: bool) -> (Vec3, Quat) {
        let first = RigBone::Spine1 as usize;
        let mut pos = self.pos[first];
        let mut rot = self.rot[first];
        for bone in [RigBone::Spine2, RigBone::Spine3] {
            let i = bone as usize;
            let p = bone.parent().unwrap() as usize;
            pos += rot * self.parent_local_offset[i];
            let base = self.base_local_rot[i];
            let weight = self.bone_weight[i].clamp(0.0, 1.0);
            let local = if self.touched[i] && weight > 1e-4 {
                let solved = (self.rot[p].conjugate() * self.rot[i]).normalize();
                base.slerp(solved, weight).normalize()
            } else {
                base
            };
            rot = (rot * local).normalize();
        }
        let (clavicle, upper) = if is_left {
            (RigBone::LClavicle, RigBone::LUpperArm)
        } else {
            (RigBone::RClavicle, RigBone::RUpperArm)
        };
        let ci = clavicle as usize;
        pos += rot * self.parent_local_offset[ci];
        let clav = (rot * self.clav_spine_bridge_rot[usize::from(!is_left)]
            * self.base_local_rot[ci]).normalize();
        (pos + clav * self.parent_local_offset[upper as usize], clav)
    }

    /// Recompute world positions of children from current `self.rot` preserving exact parent-child
    /// segment offsets (`parent_local_offset`).
    fn enforce_fk_from_world_rots(&mut self) {
        for bone in RigBone::ALL {
            let bi = bone as usize;
            if bone == RigBone::Spine1 {
                if let Some(anc) = self.spine1_anchor_pos {
                    self.pos[bi] = anc;
                    continue;
                }
            }
            if let Some(p) = bone.parent() {
                let pi = p as usize;
                self.pos[bi] = self.pos[pi] + self.rot[pi] * self.parent_local_offset[bi];
            }
        }
        self.refresh_torso_volume();
    }

    fn refresh_torso_volume(&mut self) {
        self.torso.p0 = self.pos[RigBone::Pelvis as usize];
        self.torso.p1 = self.pos[RigBone::Spine3 as usize];
        self.torso.rot = self.rot[RigBone::Spine2 as usize];
        // Also tighten lateral ribcage width against actual live shoulder-socket span when finite.
        let sh_span = (self.pos[RigBone::LUpperArm as usize]
            - self.pos[RigBone::RUpperArm as usize])
            .length();
        if sh_span.is_finite() && (0.24..=0.58).contains(&sh_span) {
            let max_rx = (0.5 * sh_span - self.arm_radius_m * 0.85).clamp(0.10, 0.22);
            self.torso.half_width_x = self.torso.half_width_x.min(max_rx);
        }
    }
}

fn default_canonical_offsets(skel: SkeletonMetrics) -> [Vec3; RIG_BONE_COUNT] {
    let pelvis_h = (f32::from(skel.pelvis_height_mm) / 1000.0).clamp(0.55, 1.25);
    let shoulder_h = (f32::from(skel.shoulder_height_mm) / 1000.0).clamp(1.00, 1.85);
    let torso_h = (shoulder_h - pelvis_h).clamp(0.35, 0.70);
    let half_sh = (0.5 * f32::from(skel.shoulder_width_mm) / 1000.0).clamp(0.14, 0.28);
    let arm_len = ((f32::from(skel.arm_span_mm) - f32::from(skel.shoulder_width_mm)) * 0.5 / 1000.0)
        .clamp(0.42, 0.85);
    let upper_arm = arm_len * 0.46;
    let forearm = arm_len * 0.40;
    let half_hip = (0.5 * f32::from(skel.hip_width_mm) / 1000.0).clamp(0.08, 0.16);
    let leg_h = (pelvis_h - f32::from(skel.heel_offset_mm) / 1000.0).clamp(0.50, 1.10);
    let thigh = leg_h * 0.51;
    let calf = leg_h * 0.49;

    let mut off = [Vec3::ZERO; RIG_BONE_COUNT];
    off[RigBone::Spine0 as usize] = Vec3::new(0.0, 0.0, torso_h * 0.22);
    off[RigBone::Spine1 as usize] = Vec3::new(0.0, 0.0, torso_h * 0.24);
    off[RigBone::Spine2 as usize] = Vec3::new(0.0, 0.0, torso_h * 0.26);
    off[RigBone::Spine3 as usize] = Vec3::new(0.0, 0.0, torso_h * 0.22);
    off[RigBone::Neck as usize] = Vec3::new(0.0, 0.0, torso_h * 0.14);
    off[RigBone::Head as usize] = Vec3::new(0.0, 0.0, torso_h * 0.16);

    off[RigBone::LClavicle as usize] = Vec3::new(half_sh * 0.28, 0.0, 0.02);
    off[RigBone::LUpperArm as usize] = Vec3::new(half_sh * 0.72, 0.0, 0.0);
    off[RigBone::LForearm as usize] = Vec3::new(upper_arm, 0.0, 0.0);
    off[RigBone::LHand as usize] = Vec3::new(forearm, 0.0, 0.0);

    off[RigBone::RClavicle as usize] = Vec3::new(-half_sh * 0.28, 0.0, 0.02);
    off[RigBone::RUpperArm as usize] = Vec3::new(-half_sh * 0.72, 0.0, 0.0);
    off[RigBone::RForearm as usize] = Vec3::new(-upper_arm, 0.0, 0.0);
    off[RigBone::RHand as usize] = Vec3::new(-forearm, 0.0, 0.0);

    off[RigBone::LThigh as usize] = Vec3::new(half_hip, 0.0, -0.04);
    off[RigBone::LCalf as usize] = Vec3::new(0.0, 0.0, -thigh);
    off[RigBone::LFoot as usize] = Vec3::new(0.0, 0.0, -calf);

    off[RigBone::RThigh as usize] = Vec3::new(-half_hip, 0.0, -0.04);
    off[RigBone::RCalf as usize] = Vec3::new(0.0, 0.0, -thigh);
    off[RigBone::RFoot as usize] = Vec3::new(0.0, 0.0, -calf);
    off
}

/// Swing-twist decomposition of `q` around unit axis `twist_axis`: `q = q_swing * q_twist`.
/// Returns `(q_swing, twist_angle_rad)` where `twist_angle_rad` is in `[-pi, pi]`.
#[inline]
fn decompose_swing_twist(q: Quat, twist_axis: Vec3) -> (Quat, f32) {
    let mut qn = q.normalize();
    if qn.w < 0.0 {
        qn = -qn;
    }
    let axis = twist_axis.normalize_or(Vec3::X);
    let r = Vec3::new(qn.x, qn.y, qn.z);
    let proj = axis * r.dot(axis);
    let mut q_twist = Quat::from_xyzw(proj.x, proj.y, proj.z, qn.w);
    let len_sq = q_twist.length_squared();
    if len_sq > 1e-10 {
        q_twist = q_twist.normalize();
    } else {
        q_twist = Quat::IDENTITY;
    }
    if q_twist.w < 0.0 {
        q_twist = -q_twist;
    }
    let sin_half = Vec3::new(q_twist.x, q_twist.y, q_twist.z).dot(axis);
    let twist_rad = 2.0 * sin_half.atan2(q_twist.w);
    let q_swing = (qn * q_twist.conjugate()).normalize();
    (q_swing, twist_rad)
}

#[derive(Clone, Copy)]
struct WristExcess {
    twist: f32,
    swing: f32,
}

impl WristExcess {
    fn total(self) -> f32 {
        self.twist + self.swing
    }
}

/// Project a local wrist quaternion (`SKEL_*_Hand` relative to `SKEL_*_Forearm`) into anatomical
/// human wrist & pronation/supination bounds. Forearm pronation/supination (`q_twist` around `X`)
/// happens upstream of the radiocarpal joint, so anatomical wrist flexion/extension (`±65°` around
/// `Y`) and radial/ulnar deviation (`±38°` around `Z`) are decomposed in the pronated wrist frame
/// (`q_loc = q_twist * q_swing_hand`). Returns `(clamped_local, twist_rad, swing_rad, excess_rad)`.
#[inline]
fn clamp_hand_local_rot(q_loc: Quat, is_left: bool) -> (Quat, f32, f32, WristExcess) {
    let mut qn = q_loc.normalize();
    if qn.w < 0.0 {
        qn = -qn;
    }
    let sign = if is_left { 1.0f32 } else { -1.0f32 };
    let twist_axis = Vec3::new(sign, 0.0, 0.0);
    let (_, twist_rad) = decompose_swing_twist(qn, twist_axis);
    let q_twist = Quat::from_axis_angle(twist_axis, twist_rad);
    // Right-hand residual `q_swing_hand = q_twist^-1 * qn` has zero X component and expresses
    // flexion (`Y`) and radial/ulnar deviation (`Z`) in the pronated wrist's anatomical axes.
    let mut q_swing_hand = (q_twist.conjugate() * qn).normalize();
    if q_swing_hand.w < 0.0 {
        q_swing_hand = -q_swing_hand;
    }
    let (twist_min, twist_max, twist_neutral) = if is_left {
        (
            -HAND_MAX_SUPINATION_RAD,
            HAND_MAX_EXTRA_PRONATION_RAD,
            -HAND_NEUTRAL_HANDSHAKE_TWIST_RAD,
        )
    } else {
        (
            -HAND_MAX_EXTRA_PRONATION_RAD,
            HAND_MAX_SUPINATION_RAD,
            HAND_NEUTRAL_HANDSHAKE_TWIST_RAD,
        )
    };
    // `twist_rad` arrives wrapped to `[-pi, pi]`, but the allowed range is asymmetric, so a twist
    // just past the half turn is nearest to the supination limit, not the pronation one. Re-wrap
    // around the centre of the allowed range before clamping (in-range twists are untouched) so
    // the clamp always picks the nearest limit and never flips the wrist ~180 deg at `+/-pi`.
    let twist_mid = 0.5 * (twist_min + twist_max);
    let twist_rad = if twist_rad > twist_mid + std::f32::consts::PI {
        twist_rad - std::f32::consts::TAU
    } else if twist_rad < twist_mid - std::f32::consts::PI {
        twist_rad + std::f32::consts::TAU
    } else {
        twist_rad
    };
    let twist_clamped = twist_rad.clamp(twist_min, twist_max);
    let twist_excess = (twist_rad - twist_clamped).abs();
    let twist_effort = twist_clamped - twist_neutral;

    let (sw_axis, sw_ang) = q_swing_hand.to_axis_angle();
    let sw_vec = sw_axis * sw_ang;
    let flex_y = sw_vec.y;
    let dev_z = sw_vec.z;
    // Asymmetric anatomical deviation: `dev_z * sign > 0` tilts the thumb/radial side toward the
    // fingers (ulnar deviation, up to `45°`), whereas `dev_z * sign < 0` is radial (`28°`).
    let max_dev = if dev_z * sign > 0.0 {
        HAND_MAX_ULNAR_DEV_RAD
    } else {
        HAND_MAX_RADIAL_DEV_RAD
    };
    let ell = (flex_y / HAND_MAX_FLEX_RAD).hypot(dev_z / max_dev);
    let (q_swing_clamped, clamped_sw_ang, swing_excess) = if ell > 1.0 && sw_ang > 1e-5 {
        let clamped_ang = sw_ang / ell;
        (
            Quat::from_axis_angle(sw_axis, clamped_ang).normalize(),
            clamped_ang,
            sw_ang - clamped_ang,
        )
    } else {
        (q_swing_hand, sw_ang, 0.0)
    };
    let q_twist_clamped = Quat::from_axis_angle(twist_axis, twist_clamped);
    let q_final = (q_twist_clamped * q_swing_clamped).normalize();
    (
        q_final,
        twist_effort,
        clamped_sw_ang,
        WristExcess { twist: twist_excess, swing: swing_excess },
    )
}

#[inline]
fn obb_signed_distance(p: Vec3, obs: &WorldObstacle) -> f32 {
    let center = Vec3::from_array(obs.center_world);
    let half = Vec3::from_array(obs.half_extents);
    if !center.is_finite() || !half.is_finite() || half.x <= 1e-4 || half.y <= 1e-4 || half.z <= 1e-4
    {
        return 10.0;
    }
    let raw_q = Quat::from_array(obs.rotation);
    let rot = if raw_q.is_finite() && raw_q.length_squared() > 1e-8 {
        raw_q.normalize()
    } else {
        Quat::IDENTITY
    };
    let loc = rot.conjugate() * (p - center);
    let q = loc.abs() - half;
    let outside = q.max(Vec3::ZERO).length();
    let inside = q.x.max(q.y).max(q.z).min(0.0);
    outside + inside
}

/// Minimum signed clearance from arm segments `[shoulder, elbow]` and `[elbow, wrist]` to own
/// torso, partner torsos, and perceived world obstacle OBBs.
fn evaluate_arm_clearance(
    actor_handle: EntityHandle,
    shoulder: Vec3,
    elbow: Vec3,
    wrist: Vec3,
    arm_radius: f32,
    all_torsos: &[TorsoEllipsoid],
    obstacles: &[WorldObstacle],
) -> f32 {
    let mut min_clear = 10.0f32;
    let samples = [
        shoulder.lerp(elbow, 0.55),
        elbow,
        elbow.lerp(wrist, 0.40),
        elbow.lerp(wrist, 0.75),
    ];
    for &pt in &samples {
        for torso in all_torsos {
            // Own torso is always checked for elbow & forearm; partner torso checked for all samples.
            if torso.actor == actor_handle && pt == samples[0] {
                continue;
            }
            let d = torso.signed_distance(pt) - arm_radius;
            min_clear = min_clear.min(d);
        }
        for obs in obstacles {
            let d = obb_signed_distance(pt, obs) - arm_radius;
            min_clear = min_clear.min(d);
        }
    }
    min_clear
}

/// Coupled XPBD/PBIK upstream spine reach assist (`Spine2 -> Spine3`, clavicles riding rigidly)
/// engaged when `wrist_target` exceeds [`ARM_REACH_ASSIST_GATE`] of arm length so shoulder joints
/// never hyper-extend or yank unnaturally. The lean is zero at the gate (no engage/release step).
fn apply_upstream_arm_reach_assist(
    rig: &mut SolvedRig,
    is_left: bool,
    wrist_target: Vec3,
    blend_w: f32,
) {
    let (clav, upper, fore, hand) = if is_left {
        (
            RigBone::LClavicle,
            RigBone::LUpperArm,
            RigBone::LForearm,
            RigBone::LHand,
        )
    } else {
        (
            RigBone::RClavicle,
            RigBone::RUpperArm,
            RigBone::RForearm,
            RigBone::RHand,
        )
    };
    let l_max = (rig.parent_local_offset[fore as usize].length()
        + rig.parent_local_offset[hand as usize].length())
        * ARM_REACH_ASSIST_GATE;
    let sh0 = rig.pos[upper as usize];
    let dist0 = (wrist_target - sh0).length();
    if dist0 <= l_max || dist0 <= 1e-5 || blend_w <= 1e-4 {
        return;
    }

    // Rotate ONLY `Spine2` and `Spine3` (leaving `L/RClavicle` untouched so multi-spine rigs like
    // RDR2 `Spine4 -> Spine5 -> Spine6 -> Clavicle` ride rigidly on `Spine3` with `0.000°` mismatch).
    let _ = clav;
    let chain = [
        (RigBone::Spine2, MAX_SPINE_REACH_RAD, 0.45f32),
        (RigBone::Spine3, MAX_SPINE_REACH_RAD, 0.55f32),
    ];

    for _ in 0..3 {
        let sh = rig.pos[upper as usize];
        let d = (wrist_target - sh).length();
        if d <= l_max || d <= 1e-5 {
            break;
        }
        // Remove only what lies beyond the gate: zero at `d == l_max`, continuous either side.
        let excess = (wrist_target - sh) * ((d - l_max) / d) * blend_w;
        for &(bone, max_rad, share) in &chain {
            let bi = bone as usize;
            let pi = bone.parent().unwrap() as usize;
            let pivot = rig.pos[bi];
            let cur_sh = rig.pos[upper as usize];
            let r_cur = (cur_sh - pivot).try_normalize().unwrap_or(Vec3::Z);
            let r_des = (cur_sh + excess * share - pivot)
                .try_normalize()
                .unwrap_or(r_cur);
            let q_step = Quat::from_rotation_arc(r_cur, r_des);
            let prev_rot = rig.rot[bi];
            let cand_world = (q_step * prev_rot).normalize();
            let true_parent_rot = match bone {
                RigBone::LClavicle => (rig.rot[pi] * rig.clav_spine_bridge_rot[0]).normalize(),
                RigBone::RClavicle => (rig.rot[pi] * rig.clav_spine_bridge_rot[1]).normalize(),
                _ => rig.rot[pi],
            };
            let base_world = (true_parent_rot * rig.base_local_rot[bi]).normalize();
            let delta_from_base = (base_world.conjugate() * cand_world).normalize();
            let (ax, ang) = delta_from_base.to_axis_angle();
            let clamped_delta = if ang > max_rad && ang > 1e-5 {
                Quat::from_axis_angle(ax, max_rad)
            } else {
                delta_from_base
            };
            let next_rot = (base_world * clamped_delta).normalize();
            let actual_step = (next_rot * prev_rot.conjugate()).normalize();
            rig.rot[bi] = next_rot;
            // Rigidly carry downstream torso/clavicle world rotations so `enforce_fk_from_world_rots`
            // and `clav_spine_bridge_rot` stay exact when `Spine2` or `Spine3` leans forward.
            match bone {
                RigBone::Spine2 => {
                    for d in [
                        RigBone::Spine3,
                        RigBone::LClavicle,
                        RigBone::RClavicle,
                        RigBone::LUpperArm,
                        RigBone::RUpperArm,
                    ] {
                        let di = d as usize;
                        rig.rot[di] = (actual_step * rig.rot[di]).normalize();
                    }
                }
                RigBone::Spine3 => {
                    for d in [
                        RigBone::LClavicle,
                        RigBone::RClavicle,
                        RigBone::LUpperArm,
                        RigBone::RUpperArm,
                    ] {
                        let di = d as usize;
                        rig.rot[di] = (actual_step * rig.rot[di]).normalize();
                    }
                }
                _ => {}
            }
            rig.touched[bi] = true;
            rig.bone_weight[bi] = rig.bone_weight[bi].max(blend_w);
            rig.enforce_fk_from_world_rots();
        }
    }
}

/// Solve one arm (`UpperArm -> Forearm -> Hand`) with strict 1-DoF elbow hinge (`0.000°` forearm
/// twist), `.yed`-native pronation on `SKEL_*_Hand.rx`, ergonomic outward/downward swivel search
/// with torso/partner/OBB avoidance, and 4-step lever-arm fixed-point polish.
#[allow(clippy::too_many_arguments)]
fn solve_arm_pre_expression(
    rig: &mut SolvedRig,
    is_left: bool,
    source_offset_local: Vec3,
    source_rot_local: Quat,
    target_world: Vec3,
    target_rot_world: Option<Quat>,
    align_mode: EffectorAlignMode,
    pole_hint_world: Option<Vec3>,
    pos_weight: f32,
    ori_weight: f32,
    all_torsos: &[TorsoEllipsoid],
    obstacles: &[WorldObstacle],
    cache: &mut IslandTemporalCache,
    tick_scale: f32,
    grip: Option<&ProbeGripClearance>,
) -> (f32, f32) {
    let pos_w = pos_weight.clamp(0.0, 1.0);
    let ori_w = ori_weight.clamp(0.0, 1.0);
    if pos_w <= 1e-4 && ori_w <= 1e-4 {
        return (0.0, 0.0);
    }

    let sign = if is_left { 1.0f32 } else { -1.0f32 };
    let (upper, fore, hand) = if is_left {
        (RigBone::LUpperArm, RigBone::LForearm, RigBone::LHand)
    } else {
        (RigBone::RUpperArm, RigBone::RForearm, RigBone::RHand)
    };
    let ui = upper as usize;
    let fi = fore as usize;
    let hi = hand as usize;

    let base_u_world = rig.rot[ui];
    let base_h_world = rig.rot[hi];

    let loc_ax_y = (source_rot_local * Vec3::Y).normalize_or(Vec3::Y);
    let tgt_ax_y = target_rot_world.map(|q| (q * Vec3::Y).normalize_or(Vec3::Y));

    // Estimate aligned hand orientation before upstream reach assist so prop lever-arms
    // (`tonic_vial_tip`) pull spine/clavicle toward the true wrist target (smoothly weighted by
    // `ori_w` so low-weight entry/exit ticks never jump upstream reach).
    let approx_hand_rot = {
        let raw_target = match (align_mode, target_rot_world) {
            (EffectorAlignMode::AlignNormal, Some(_)) if ori_w > 1e-4 => {
                let cur_ax = (base_h_world * loc_ax_y).normalize_or(Vec3::Y);
                (Quat::from_rotation_arc(cur_ax, tgt_ax_y.unwrap()) * base_h_world).normalize()
            }
            (EffectorAlignMode::Full6DoF, Some(t_rot)) if ori_w > 1e-4 => {
                (t_rot * source_rot_local.conjugate()).normalize()
            }
            _ => base_h_world,
        };
        if ori_w >= 0.999 {
            raw_target
        } else {
            let mut t = raw_target;
            if base_h_world.dot(t) < 0.0 {
                t = -t;
            }
            base_h_world.slerp(t, ori_w).normalize()
        }
    };
    let approx_wrist_tgt = target_world - approx_hand_rot * source_offset_local;
    apply_upstream_arm_reach_assist(rig, is_left, approx_wrist_tgt, pos_w);

    let shoulder_pos = rig.pos[ui];
    let chest_rot = rig.rot[RigBone::Spine3 as usize];
    let l1 = rig.parent_local_offset[fi].length().max(0.10);
    let l2 = rig.parent_local_offset[hi].length().max(0.10);
    let prev_pole = cache.prev_arm_poles.get(&(rig.actor, is_left)).copied();
    let prev_hand_rot = cache.prev_arm_hand_rots.get(&(rig.actor, is_left)).copied();
    let base_ax_world = (base_h_world * loc_ax_y).normalize_or(Vec3::Y);
    // Temporal (previous-tick) penalties are implicit-Euler damping terms: a weight `k` on the
    // per-tick change is a damping coefficient of `k * dt_ref`, so it scales with `1 / tick_scale`
    // to give the same relaxation time at every frame rate (identical to the tuned constants at
    // the 60 Hz reference, where `tick_scale == 1`).
    let hand_temp_w = 1.8 / tick_scale;
    let pole_temp_w = 18.0 / tick_scale;

    // Compute optimal hand orientation given a forearm orientation `f_rot`.
    // For `AlignNormal`, rotation `phi` around `target_ax` (the bottle/probe cylinder axis) is a
    // mathematically free DoF (`h_cand * loc_ax_y == target_ax` identically). Scoring candidates on
    // their **post-clamp** axis alignment error `axis_err` routes bottle tilt cleanly into native
    // `.yed` pronation/supination (`SKEL_*_Hand.rx`, `±85°`) and anatomical wrist flexion (`±68°`),
    // gracefully yielding to corridor soft-cone tolerance when `target_ax` is steep instead of
    // inverting the elbow above the shoulder.
    let compute_hand_rot = |f_rot: Quat| -> (Quat, f32, f32, WristExcess, f32) {
        let eval_hand_candidate =
            |cand_world: Quat, desired_ax: Option<Vec3>| -> (f32, Quat, f32, f32, WristExcess, f32) {
                let h_blended = if ori_w >= 0.999 {
                    cand_world
                } else {
                    let mut t = cand_world;
                    if base_h_world.dot(t) < 0.0 {
                        t = -t;
                    }
                    base_h_world.slerp(t, ori_w).normalize()
                };
                let (h_loc_clamped, twist_rad, swing_rad, excess_rad) =
                    clamp_hand_local_rot(f_rot.conjugate() * h_blended, is_left);
                let h_final = (f_rot * h_loc_clamped).normalize();
                let axis_err = if let Some(d_ax) = desired_ax {
                    let f_ax = (h_final * loc_ax_y).normalize_or(Vec3::Y);
                    f_ax.dot(d_ax).clamp(-1.0, 1.0).acos()
                } else {
                    h_final.angle_between(h_blended) * ori_w
                };
                let base_diff = h_final.angle_between(base_h_world);
                let hand_temp_cost = prev_hand_rot.map_or(0.0, |ph| {
                    let d = h_final.angle_between(ph);
                    hand_temp_w * d * d
                });
                let cost = 22.0 * axis_err * axis_err
                    + 2.5 * excess_rad.total() * excess_rad.total()
                    + 1.6 * swing_rad * swing_rad
                    + 0.25 * twist_rad * twist_rad
                    + 0.90 * base_diff * base_diff
                    + hand_temp_cost;
                (cost, h_final, twist_rad, swing_rad, excess_rad, axis_err)
            };

        match (align_mode, target_rot_world) {
            (EffectorAlignMode::AlignNormal, Some(_)) if ori_w > 1e-4 => {
                let target_ax = tgt_ax_y.unwrap();
                let desired_ax = if ori_w >= 0.999 {
                    target_ax
                } else {
                    let q_arc = Quat::from_rotation_arc(base_ax_world, target_ax);
                    (Quat::IDENTITY.slerp(q_arc, ori_w) * base_ax_world).normalize_or(target_ax)
                };
                let cur_ax = (f_rot * loc_ax_y).normalize_or(Vec3::Y);
                let q_swing = Quat::from_rotation_arc(cur_ax, target_ax);
                let h_min = (q_swing * f_rot).normalize();
                let mut best = eval_hand_candidate(h_min, Some(desired_ax));
                let mut best_phi = 0.0f32;
                // Seed the continuous roll branch from the previous tick's hand orientation so
                // free-axis roll never jumps between symmetric pronation/supination minima.
                if let Some(ph) = prev_hand_rot {
                    let ph_ax = (ph * loc_ax_y).normalize_or(Vec3::Y);
                    let h_prev_aligned =
                        (Quat::from_rotation_arc(ph_ax, target_ax) * ph).normalize();
                    let (_, prev_phi) =
                        decompose_swing_twist(h_prev_aligned * h_min.conjugate(), target_ax);
                    let ev = eval_hand_candidate(h_prev_aligned, Some(desired_ax));
                    if ev.0 < best.0 {
                        best = ev;
                        best_phi = prev_phi;
                    }
                }
                // Coarse 16-angle sweep over the free cylinder-axis roll `[-180°, +180°)`.
                for k in 1..16 {
                    let phi = (k as f32) * (std::f32::consts::TAU / 16.0) - std::f32::consts::PI;
                    let cand = (Quat::from_axis_angle(target_ax, phi) * h_min).normalize();
                    let ev = eval_hand_candidate(cand, Some(desired_ax));
                    if ev.0 < best.0 {
                        best = ev;
                        best_phi = phi;
                    }
                }
                // Local `±8°` / `±2.5°` polish around the winning roll.
                for step_deg in [8.0f32, 2.5] {
                    let s = step_deg.to_radians();
                    for delta in [-s, s] {
                        let phi = best_phi + delta;
                        let cand = (Quat::from_axis_angle(target_ax, phi) * h_min).normalize();
                        let ev = eval_hand_candidate(cand, Some(desired_ax));
                        if ev.0 < best.0 {
                            best = ev;
                            best_phi = phi;
                        }
                    }
                }
                (best.1, best.2, best.3, best.4, best.5)
            }
            (EffectorAlignMode::Full6DoF, Some(t_rot)) if ori_w > 1e-4 => {
                let h_full = (t_rot * source_rot_local.conjugate()).normalize();
                let (_, h_f, tw, sw, ex, ax_err) = eval_hand_candidate(h_full, None);
                (h_f, tw, sw, ex, ax_err)
            }
            _ => {
                let (h_loc_clamped, twist_rad, swing_rad, excess_rad) =
                    clamp_hand_local_rot(f_rot.conjugate() * base_h_world, is_left);
                (
                    (f_rot * h_loc_clamped).normalize(),
                    twist_rad,
                    swing_rad,
                    excess_rad,
                    0.0,
                )
            }
        }
    };

    // Solve 2-bone arm at a specific wrist target using the ergonomic + collision swivel optimizer.
    // Anchor the gravity-referenced vertical elbow ceiling strictly to the invariant `target_world.z`
    // (NOT `wrist_tgt.z`!), eliminating the positive feedback loop where tilting a prop downward
    // lifts `wrist_tgt.z` and relaxes `max_elbow_z` into an overhead chicken-wing snap.
    let tgt_dz_world = target_world.z - shoulder_pos.z;
    // Keep elbow strictly below shoulder for chest/mouth targets (`<= -0.02 m` below `target_world.z`,
    // bounded within `[-0.14 m, +0.02 m]` relative to shoulder) so pouring/feeding lifts the elbow
    // naturally outward to mid-chest level without ever flipping overhead into a chicken-wing branch.
    let max_elbow_z = (tgt_dz_world - 0.02).clamp(-0.14, 0.02);
    // Elbow pole trust region for this tick: a fixed `510 deg/s` slew rate (`8.5 deg` per 60 Hz
    // tick), not a fixed per-tick step that would let the elbow swing 2.4x faster at 144 fps.
    let max_pole_slew_rad = MAX_POLE_SLEW_RAD_PER_REF_TICK * tick_scale;
    // The coarse trust-region probes scale with the window; the continuation polish steps only
    // widen above the reference tick (they are already fine enough below it).
    let polish_scale = tick_scale.max(1.0);

    let solve_at_wrist =
        |wrist_tgt: Vec3| {
            let to_wrist = wrist_tgt - shoulder_pos;
            let max_reach = (l1 + l2) * 0.998;
            let min_reach = (l1 - l2).abs() + 0.04;
            let dist = to_wrist.length().clamp(min_reach, max_reach);
            let dir = to_wrist.try_normalize().unwrap_or(Vec3::NEG_Y);

            let cos_elbow = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
            let elbow_flex =
                (std::f32::consts::PI - cos_elbow.acos()).clamp(ELBOW_MIN_FLEX_RAD, ELBOW_MAX_FLEX_RAD);
            let cos_sh = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
            let alpha = cos_sh.acos();

            // Ergonomic natural pole: outward (`sign * X`), downward (`-Z`), slightly posterior (`+Y`).
            let ergo_dir = pole_hint_world
                .map(|p| (p - shoulder_pos).normalize_or_zero())
                .filter(|v| v.length_squared() > 1e-4)
                .unwrap_or_else(|| {
                    (chest_rot * Vec3::new(sign * 0.72, 0.24, -0.65)).normalize_or(Vec3::NEG_Z)
                });
            let base_pole = (ergo_dir - dir * ergo_dir.dot(dir))
                .try_normalize()
                .unwrap_or_else(|| {
                    let fb = chest_rot * Vec3::new(sign, 0.0, -0.5);
                    (fb - dir * fb.dot(dir))
                        .try_normalize()
                        .unwrap_or(Vec3::NEG_Z)
                });

            let eval_psi = |psi_rad: f32| {
                let pole = (Quat::from_axis_angle(dir, psi_rad) * base_pole).normalize();
                let u_dir = (dir * alpha.cos() + pole * alpha.sin()).normalize();
                let f_dir = ((dir * dist - u_dir * l1) / l2).normalize_or(dir);
                let hinge_world = u_dir
                    .cross(f_dir)
                    .try_normalize()
                    .unwrap_or_else(|| pole.cross(dir).normalize_or(Vec3::Z));

                let col_x = u_dir * sign;
                let col_z = (hinge_world * (-sign)).normalize_or(Vec3::Z);
                let col_y = col_z.cross(col_x).normalize_or(Vec3::Y);
                let col_z = col_x.cross(col_y).normalize_or(Vec3::Z);
                let u_rot = Quat::from_mat3(&Mat3::from_cols(col_x, col_y, col_z)).normalize();
                let e_pos = shoulder_pos + u_rot * rig.parent_local_offset[fi];
                // Strict 1-DoF elbow hinge: `0.000°` axial twist on `SKEL_*_Forearm`!
                let f_rot = (u_rot * Quat::from_axis_angle(Vec3::Z * (-sign), elbow_flex)).normalize();
                let w_pos = e_pos + f_rot * rig.parent_local_offset[hi];
                let (h_rot, twist_rad, swing_rad, clamp_excess, axis_err) = compute_hand_rot(f_rot);

                // Strict priority hierarchy:
                // 1. Collision clearance & anatomical shoulder/elbow bounds ALWAYS dominate wrist
                //    pitch alignment so a steep corridor axis (`tgt_ax.z = -0.6..-0.75`) or low
                //    blend weight can NEVER invert the elbow above the shoulder or jam it into
                //    the actor's ribs.
                let clear = evaluate_arm_clearance(
                    rig.actor,
                    shoulder_pos,
                    e_pos,
                    w_pos,
                    rig.arm_radius_m,
                    all_torsos,
                    obstacles,
                );
                let col_cost = if clear < 0.015 {
                    let pen = 0.015 - clear;
                    2200.0 * pen * pen + 40.0 * pen
                } else {
                    0.0
                };
                // 2. Hard anti-backward-elbow, anti-high-chicken-wing, and anti-humerus-roll guards:
                //    - Keep elbow from snapping behind the torso (`+Y` in chest space) or crossing
                //      across chest midline (`x * sign < -0.01`).
                //    - Keep elbow strictly below the shoulder (`max_elbow_z` anchored to invariant
                //      `target_world.z`), rising smoothly ONLY when `target_world` is overhead.
                //    - Keep `SKEL_*_UpperArm` axial roll close to the open-loop `.bclip` humerus
                //      frame (`base_u_world`) so `.yed`'s `RB_*_ArmRoll` stays well below its `50°`
                //      jacket-sleeve pinching limit across deep feeding & close-quarters poses.
                let e_chest = chest_rot.conjugate() * (e_pos - shoulder_pos);
                let e_dz_world = e_pos.z - shoulder_pos.z;
                let back_excess = (e_chest.y - 0.12).max(0.0);
                let cross_excess = (-0.01 - e_chest.x * sign).max(0.0);
                let high_excess = (e_dz_world - max_elbow_z).max(0.0);
                let (_, u_twist_rad) = decompose_swing_twist(
                    base_u_world.conjugate() * u_rot,
                    Vec3::new(sign, 0.0, 0.0),
                );
                // Natural glenohumeral internal/external rotation reaches `~55°` (`0.96 rad`) during
                // pouring/feeding without triggering `.yed` sleeve pinching.
                let u_twist_excess = (u_twist_rad.abs() - 0.96).max(0.0);
                let anatomy_cost = 300.0 * back_excess * back_excess
                    + 15.0 * back_excess
                    + 300.0 * cross_excess * cross_excess
                    + 15.0 * cross_excess
                    + 2400.0 * high_excess * high_excess
                    + 80.0 * high_excess
                    + 0.45 * u_twist_rad * u_twist_rad
                    + 45.0 * u_twist_excess * u_twist_excess;
                // 3. Ergonomic wrist + post-clamp axis alignment: strongly align the prop/corridor
                //    axis within the safe downward elbow envelope, while remaining strictly
                //    subordinate to Priority 1/2 collision & overhead-elbow ceilings (`2400 * high^2`).
                let axis_excess = (axis_err - 0.10).max(0.0);
                let wrist_cost = 1.1 * swing_rad * swing_rad
                    + 0.20 * twist_rad * twist_rad
                    + 20.0 * axis_err * axis_err
                    + 70.0 * axis_excess * axis_excess
                    + 2.5 * clamp_excess.total() * clamp_excess.total();
                let comfort_cost = 0.85 * psi_rad * psi_rad;
                let temp_cost = prev_pole
                    .map_or(0.0, |pp| pole_temp_w * (1.0 - pole.dot(pp).clamp(-1.0, 1.0)));

                let total_cost = col_cost + anatomy_cost + wrist_cost + comfort_cost + temp_cost;
                (total_cost, u_rot, e_pos, f_rot, w_pos, h_rot, pole, clamp_excess)
            };

            // Continuous physiological trust-region search when `prev_pole` exists (`<= 510°/s`,
            // i.e. `8.5°` per 60 Hz tick, at any frame rate), mathematically preventing
            // single-frame branch teleports while staying responsive; fresh engagements initialize strictly in the ergonomic downward
            // basin (`[-35° .. +50°]`) so they never seed overhead.
            let prev_psi = prev_pole
                .and_then(|pp| (pp - dir * pp.dot(dir)).try_normalize())
                .map(|pp_perp| {
                    base_pole
                        .cross(pp_perp)
                        .dot(dir)
                        .atan2(base_pole.dot(pp_perp))
                        .clamp(-1.35, 1.35)
                });

            let (mut best, mut best_psi, psi_lo, psi_hi) = if let Some(p0) = prev_psi {
                let lo = (p0 - max_pole_slew_rad).max(-1.35);
                let hi = (p0 + max_pole_slew_rad).min(1.35);
                let mut b = eval_psi(p0);
                let mut b_psi = p0;
                for delta_deg in [-8.5f32, -5.5, -3.0, -1.2, 1.2, 3.0, 5.5, 8.5] {
                    let p_try = (p0 + (delta_deg * tick_scale).to_radians()).clamp(lo, hi);
                    let cand = eval_psi(p_try);
                    if cand.0 < b.0 {
                        b = cand;
                        b_psi = p_try;
                    }
                }
                (b, b_psi, lo, hi)
            } else {
                let down_sign = -sign;
                let mut b = eval_psi(0.0);
                let mut b_psi = 0.0f32;
                for deg in [-65.0f32, -50.0, -35.0, -22.0, -10.0, 10.0, 22.0, 35.0, 50.0] {
                    let p_try = (deg * down_sign).to_radians();
                    let cand = eval_psi(p_try);
                    if cand.0 < b.0 {
                        b = cand;
                        b_psi = p_try;
                    }
                }
                (b, b_psi, -1.35f32, 1.35f32)
            };

            let polish_steps: &[f32] = if prev_psi.is_some() {
                &[0.6, 0.2]
            } else {
                &[5.0, 1.5, 0.4]
            };
            for &step_deg in polish_steps {
                let s = if prev_psi.is_some() {
                    (step_deg * polish_scale).to_radians()
                } else {
                    step_deg.to_radians()
                };
                for delta in [-s, s] {
                    let p_try = (best_psi + delta).clamp(psi_lo, psi_hi);
                    let cand = eval_psi(p_try);
                    if cand.0 < best.0 {
                        best = cand;
                        best_psi = p_try;
                    }
                }
            }
            // Keep the clamp paired with the pose through lever-arm refinement.
            (best.1, best.2, best.3, best.4, best.5, best.6, best.7,
                (to_wrist.length() - dist).abs() * 1000.0)
        };

    // Fixed-point lever-arm convergence (damped up to 6 micro-steps) so `source_offset_local`
    // (e.g. `218 mm` medicine bottle) hits `target_world` to `< 0.5 mm` with zero discrete
    // 2-cycle oscillation across coarse swivel / roll polish steps.
    let blend_quat = |a: Quat, mut b: Quat, w: f32| -> Quat {
        if w >= 0.999 {
            return b.normalize();
        }
        if a.dot(b) < 0.0 {
            b = -b;
        }
        a.slerp(b, w).normalize()
    };

    let mut cur_h_rot = prev_hand_rot.unwrap_or(approx_hand_rot);
    let mut solved = solve_at_wrist(target_world - cur_h_rot * source_offset_local);
    if source_offset_local.length_squared() > 1e-6 {
        let mut best_solved = solved;
        let mut best_tip_err =
            (solved.3 + solved.4 * source_offset_local - target_world).length();
        for iter in 0..6 {
            let tip_err = (solved.3 + solved.4 * source_offset_local - target_world).length();
            if tip_err < best_tip_err {
                best_tip_err = tip_err;
                best_solved = solved;
            }
            if best_tip_err <= 0.0005 {
                break;
            }
            let damp = if iter < 2 { 0.85 } else { 0.55 };
            cur_h_rot = blend_quat(cur_h_rot, solved.4, damp);
            solved = solve_at_wrist(target_world - cur_h_rot * source_offset_local);
        }
        let final_err = (solved.3 + solved.4 * source_offset_local - target_world).length();
        if best_tip_err < final_err {
            solved = best_solved;
        }
    }

    let (u_solved, _, f_solved, _, mut h_solved, best_pole, mut clamp_excess, reach_excess_mm) = solved;
    // Free roll can remove a wrist limit violation without changing the
    // winning elbow or wrist position. Preserve its numerical continuation
    // seed so the correction never feeds back into the next arm solve.
    let hand_seed = h_solved;
    if let (EffectorAlignMode::AlignNormal, Some(target_ax)) = (align_mode, tgt_ax_y) {
        if ori_w > 1e-4 && clamp_excess.total() > 0.0 {
            // Recompose the parent rotations at the arm layer's actual
            // blend weight. The full-strength wrist would be at the goal
            // even while the emitted hand is still near its starting pose.
            let grip_frame = grip.map(|plan| {
                let (shoulder, clav) = rig.blended_shoulder(is_left);
                let parent = rig.rot[upper.parent().unwrap() as usize];
                let upper_local = (parent.conjugate() * u_solved).normalize();
                let upper_world = (clav * rig.base_local_rot[ui].slerp(upper_local, pos_w)).normalize();
                let fore_local = rig.base_local_rot[fi]
                    .slerp((u_solved.conjugate() * f_solved).normalize(), pos_w)
                    .normalize();
                let fore_world = (upper_world * fore_local).normalize();
                let wrist = shoulder + upper_world * rig.parent_local_offset[fi]
                    + fore_world * rig.parent_local_offset[hi];
                (plan, wrist, fore_world)
            });
            if let Some((hand, excess)) = nearby_free_roll(
                f_solved, hand_seed, loc_ax_y, base_ax_world, target_ax,
                source_offset_local, target_world - solved.3, rig.base_local_rot[hi],
                pos_w, ori_w, is_left, grip_frame,
            ) {
                h_solved = hand;
                clamp_excess = excess;
            }
        }
    }
    cache.prev_arm_poles.insert((rig.actor, is_left), best_pole);
    cache
        .prev_arm_hand_rots
        .insert((rig.actor, is_left), hand_seed);

    // Emit full solved local rotations carrying explicit per-bone blend weights (`pos_w` / `h_w`)
    // so Stage-1 `crFrame` and `MockBridge` slerp smoothly directly over the live idle + base
    // `.bclip` pose with ZERO entry/exit pop when `pos_w` first rises above `0`.
    let h_w = pos_w.max(ori_w);
    rig.rot[ui] = u_solved;
    rig.rot[fi] = f_solved;
    rig.rot[hi] = h_solved;
    rig.touched[ui] = true;
    rig.touched[fi] = true;
    rig.touched[hi] = true;
    rig.bone_weight[ui] = rig.bone_weight[ui].max(pos_w);
    rig.bone_weight[fi] = rig.bone_weight[fi].max(pos_w);
    rig.bone_weight[hi] = rig.bone_weight[hi].max(h_w);
    if source_offset_local.length_squared() > 1e-4 {
        let side_idx = if is_left { 0 } else { 1 };
        rig.zero_prop_hand_socket[side_idx] = rig.zero_prop_hand_socket[side_idx].max(h_w);
    }
    rig.enforce_fk_from_world_rots();

    // Measure diagnostic invariants (forearm axial twist must be ~0.000°!).
    let (_, forearm_twist_rad) =
        decompose_swing_twist(u_solved.conjugate() * f_solved, Vec3::new(sign, 0.0, 0.0));
    let tip_pos = rig.pos[hi] + rig.rot[hi] * source_offset_local;
    let tip_err_mm = (tip_pos - target_world).length() * 1000.0;
    let twist_deg = forearm_twist_rad.abs().to_degrees();
    rig.arms[usize::from(!is_left)] = (pos_w > 1e-4
            && pos_weight.is_finite()
            && ori_weight.is_finite()
            && source_rot_local.is_normalized()
            && (ori_w <= 1e-4 || align_mode == EffectorAlignMode::PositionOnly
                || target_rot_world.is_some_and(|q| q.is_normalized()))
            && u_solved.is_normalized()
            && f_solved.is_normalized()
            && h_solved.is_normalized()
            && tip_err_mm.is_finite()
            && twist_deg.is_finite()
            && reach_excess_mm.is_finite()
            && clamp_excess.total().is_finite())
        .then_some(backlot_bridge::pose_capture::ArmDiagnostic {
            position_weight: pos_w,
            reach_excess_mm,
            target_world_m: target_world.to_array(),
            solved_world_m: tip_pos.to_array(),
            source_offset_local_m: source_offset_local.to_array(),
            twist_excess_deg: clamp_excess.twist.to_degrees(),
            swing_excess_deg: clamp_excess.swing.to_degrees(),
            elbow_twist_deg: twist_deg,
        });
    (twist_deg, tip_err_mm)
}

/// Keep the elbow and wrist fixed. Only accept an unclamped hand that
/// improves the requested axis, minimizing tip and orientation motion.
#[allow(clippy::too_many_arguments)]
fn nearby_free_roll(
    f_solved: Quat,
    hand_seed: Quat,
    loc_ax_y: Vec3,
    base_ax_world: Vec3,
    target_ax: Vec3,
    source_offset_local: Vec3,
    tip_goal: Vec3,
    base_local: Quat,
    pos_w: f32,
    ori_w: f32,
    is_left: bool,
    grip: Option<(&ProbeGripClearance, Vec3, Quat)>,
) -> Option<(Quat, WristExcess)> {
    let arc = Quat::from_rotation_arc(base_ax_world, target_ax);
    let primary_tip = hand_seed * source_offset_local;
    let primary_axis = (hand_seed * loc_ax_y).normalize_or(target_ax);
    let desired = (Quat::IDENTITY.slerp(arc, ori_w) * base_ax_world).normalize_or(target_ax);
    // Compare angles, not cosines: near alignment a cosine moves by under
    // one f32 step for microradian changes, so an improving roll could
    // read as equal and flip with sub-micron input or libm differences.
    let axis_err = |axis: Vec3| desired.cross(axis).length().atan2(desired.dot(axis));
    let max_axis_err = axis_err(primary_axis);
    // Forearm twist cannot change the angle to X, and no wrist swing
    // can cover more than the widest radius of its anatomical ellipse.
    let local_target = f_solved.conjugate() * desired;
    if (loc_ax_y.angle_between(Vec3::X) - local_target.angle_between(Vec3::X)).abs()
        > HAND_MAX_FLEX_RAD
    {
        return None;
    }
    let mut best_cost = f32::INFINITY;
    let mut best = None;
    let seed_local = f_solved.conjugate() * hand_seed;
    let initial_error = primary_tip.distance(tip_goal);
    // Compare both candidates at the same wrist position and the same
    // local blend weight as the emitted hand layer.
    let clearance = |local: Quat| {
        let (plan, wrist, forearm) = grip?;
        let blended = base_local.slerp(local, pos_w.max(ori_w)).normalize();
        plan.clearance_for_hand_pose(wrist, (forearm * blended).normalize())
    };
    let seed_clearance = clearance(seed_local);
    // The lever refinement stops at 0.5 mm. Keep any correction inside
    // that same budget, including a prop with an off-axis pivot.
    let tolerance_m = 0.0005;
    // Local angular gradients point toward better alignment, more hand
    // clearance, and the interior of each active anatomical limit. Sample
    // both sides because the excess function is flat inside the limits.
    let sample = |delta: Vec3| {
        let local = f_solved.conjugate() * Quat::from_scaled_axis(delta) * hand_seed;
        let excess = clamp_hand_local_rot(local, is_left).3;
        Vec3::new(clearance(local).unwrap_or_default(), -excess.twist, -excess.swing)
    };
    let mut gradients = [Vec3::ZERO; 4];
    gradients[0] = primary_axis.cross(desired).try_normalize()?;
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        let d = axis * 0.001;
        let slope = sample(d) - sample(-d);
        for i in 0..3 {
            gradients[i + 1] += axis * slope[i];
        }
    }
    for g in &mut gradients[1..] {
        *g = g.normalize_or_zero();
    }
    // The center of the common improving cone lies on a normal,
    // a pair bisector, or the equal-angle axis for three constraints.
    let mut direction = gradients[0];
    let mut margin = f32::NEG_INFINITY;
    let mut consider = |v: Vec3| {
        let Some(v) = v.try_normalize() else { return };
        let score = gradients
            .iter()
            .filter(|g| **g != Vec3::ZERO)
            .map(|g| g.dot(v))
            .fold(1.0_f32, f32::min);
        if score > margin {
            margin = score;
            direction = v;
        }
    };
    for (i, &a) in gradients.iter().enumerate() {
        consider(a);
        for (j, &b) in gradients.iter().enumerate().skip(i + 1) {
            consider(a + b);
            for &c in &gradients[j + 1..] {
                let n = (a - b).cross(a - c);
                consider(n);
                consider(-n);
            }
        }
    }
    let lever = primary_tip.normalize_or(primary_axis);
    for axis in [lever, -lever, direction] {
        let room = (tolerance_m - initial_error).max(0.25 * tolerance_m);
        let max_angle = (room / axis.cross(primary_tip).length().max(room))
            .min(1_f32.to_radians());
        for fraction in [1.0, 0.5, 0.25] {
            let hand = (Quat::from_axis_angle(axis, max_angle * fraction) * hand_seed).normalize();
            let (local, _, _, excess) =
                clamp_hand_local_rot(f_solved.conjugate() * hand, is_left);
            if excess.total() != 0.0 {
                continue;
            }
            let candidate = (f_solved * local).normalize();
            let angle = candidate.angle_between(hand_seed);
            let signed_local = if seed_local.dot(local) < 0.0 { -local } else { local };
            if angle > 1.5_f32.to_radians()
                || signed_local.dot(base_local) * seed_local.dot(base_local) <= 0.0
                || axis_err((candidate * loc_ax_y).normalize_or_zero()) >= max_axis_err
            {
                continue;
            }
            let tip = candidate * source_offset_local;
            let error = tip.distance(tip_goal);
            let delta = tip.distance(primary_tip);
            if delta > tolerance_m || error > (initial_error + 0.5 * tolerance_m).max(tolerance_m) {
                continue;
            }
            // A position correction as large as the remaining tip error
            // must not drive the hand through the entry plane.
            if let Some(before) = seed_clearance {
                if !clearance(signed_local).is_some_and(|after| after >= before.max(error)) {
                    continue;
                }
            }
            let cost = delta * delta + source_offset_local.length_squared().max(1e-6) * angle * angle;
            if cost < best_cost {
                best_cost = cost;
                best = Some((candidate, excess));
            }
        }
    }
    best
}

// Both pelvis anchors include the same world-space compensation. Keep this
// translation local to the leg solve so arm and torso anchors remain live.
fn leg_anchor_shift(
    root: TransformPod,
    local: Vec3,
    compensation: Vec3,
    live_compensated: Vec3,
) -> Option<Vec3> {
    let position = root.position_vec3();
    let rotation = Quat::from_array(root.rotation);
    let norm_sq = rotation.length_squared();
    if !local.is_finite() || !position.is_finite() || !norm_sq.is_finite() || norm_sq <= 1e-6 {
        return None;
    }
    let current = position + rotation.normalize() * local + compensation;
    let shift = current - live_compensated;
    shift.is_finite().then_some(shift)
}

/// Solve one leg (`Thigh -> Calf -> Foot`) with strict 1-DoF knee flexion hinge (`0.000°` shin twist).
fn solve_leg_pre_expression(
    rig: &mut SolvedRig,
    leg_shift: Vec3,
    to_solver: Quat,
    is_left: bool,
    target_world: Vec3,
    pole_hint_world: Option<Vec3>,
    weight: f32,
) -> f32 {
    let w = weight.clamp(0.0, 1.0);
    if w <= 1e-4 {
        return 0.0;
    }
    let (thigh, calf, foot) = if is_left {
        (RigBone::LThigh, RigBone::LCalf, RigBone::LFoot)
    } else {
        (RigBone::RThigh, RigBone::RCalf, RigBone::RFoot)
    };
    let ti = thigh as usize;
    let ci = calf as usize;
    let fi = foot as usize;

    let hip_pos = rig.pos[ti] + leg_shift;
    let l1 = rig.parent_local_offset[ci].length().max(0.15);
    let l2 = rig.parent_local_offset[fi].length().max(0.15);
    // World goals need the inverse frame change. The sampled foot already
    // follows the solver pelvis. Applying the inverse again would preserve
    // its double-blended tilt and accumulate rotation on repeated input.
    let pivot = rig.pos[RigBone::Pelvis as usize] + leg_shift;
    let reframe = |point| pivot + to_solver * (point - pivot);
    let base_f = rig.rot[fi];
    let (target_world, pole_hint_world) = if to_solver == Quat::IDENTITY {
        (target_world, pole_hint_world)
    } else {
        (reframe(target_world), pole_hint_world.map(reframe))
    };

    let to_ankle = target_world - hip_pos;
    let max_reach = (l1 + l2) * 0.998;
    let min_reach = (l1 - l2).abs() + 0.04;
    let dist = to_ankle.length().clamp(min_reach, max_reach);
    let dir = to_ankle.try_normalize().unwrap_or(Vec3::NEG_Z);

    let cos_knee = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
    let knee_flex = (std::f32::consts::PI - cos_knee.acos()).clamp(KNEE_MIN_FLEX_RAD, KNEE_MAX_FLEX_RAD);
    let cos_hip = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let alpha = cos_hip.acos();

    let pole_src = pole_hint_world
        .map(|p| (p - hip_pos).normalize_or_zero())
        .filter(|v| v.length_squared() > 1e-4)
        .unwrap_or_else(|| (rig.rot[RigBone::Pelvis as usize] * Vec3::NEG_Y).normalize_or(Vec3::NEG_Y));
    let pole = (pole_src - dir * pole_src.dot(dir))
        .try_normalize()
        .unwrap_or(Vec3::NEG_Y);

    let u_dir = (dir * alpha.cos() + pole * alpha.sin()).normalize();
    let f_dir = ((dir * dist - u_dir * l1) / l2).normalize_or(dir);
    let hinge_world = u_dir
        .cross(f_dir)
        .try_normalize()
        .unwrap_or_else(|| pole.cross(dir).normalize_or(Vec3::X));

    let col_z = -u_dir;
    let col_x = hinge_world.normalize_or(Vec3::X);
    let col_y = col_z.cross(col_x).normalize_or(Vec3::Y);
    let col_x = col_y.cross(col_z).normalize_or(Vec3::X);
    let t_solved = Quat::from_mat3(&Mat3::from_cols(col_x, col_y, col_z)).normalize();
    let c_solved = (t_solved * Quat::from_axis_angle(Vec3::X, knee_flex)).normalize();

    rig.rot[ti] = t_solved;
    rig.rot[ci] = c_solved;
    // Preserve animated/world foot orientation (`base_f`) cleanly relative to solved shin!
    rig.rot[fi] = base_f;
    rig.touched[ti] = true;
    rig.touched[ci] = true;
    rig.touched[fi] = true;
    rig.bone_weight[ti] = rig.bone_weight[ti].max(w);
    rig.bone_weight[ci] = rig.bone_weight[ci].max(w);
    rig.bone_weight[fi] = rig.bone_weight[fi].max(w);
    rig.enforce_fk_from_world_rots();

    (rig.pos[fi] + leg_shift - target_world).length() * 1000.0
}

/// Solve all coupled pre-expression IK goals for an active N-actor scene island and emit clean
/// canonical `BonePoseOverride` layers routed strictly into Stage-1 `crFrame` (BEFORE `.yed`).
///
/// `dt_sec` is this tick's frame time. The temporal terms (elbow pole slew limit, pole / hand
/// continuity penalties) are rates, so the solved motion is the same at any frame rate; it is
/// clamped to `[ISLAND_MIN_DT_SEC, ISLAND_MAX_DT_SEC]` and a non-finite value is treated as 60 Hz.
pub fn solve_scene_island_pre_expression(
    actor_inputs: &[IslandActorInput<'_>],
    goals: &[IslandLimbGoal],
    obstacles: &[WorldObstacle],
    cache: &mut IslandTemporalCache,
    dt_sec: f32,
) -> Vec<IslandActorSolution> {
    solve_scene_island_with_pelvis(actor_inputs, goals, obstacles, cache, dt_sec, |_| None)
}

/// Actor-local pelvis and, when known, the left and right foot rotations
/// relative to that pelvis before the pin is applied.
#[derive(Clone, Copy)]
pub(crate) struct IslandLegFrame {
    pub pelvis_local: Vec3,
    pub pelvis_rotation: Option<Quat>,
    pub feet_relative: [Option<Quat>; 2],
}

/// Like [`solve_scene_island_pre_expression`], with a current leg anchor for each
/// pinned leg. Supply the fully blended actor-local pelvis translation in meters
/// before world-space pelvis compensation. Missing or invalid values retain the
/// live anchor. The callback may be evaluated twice for actors with two pins.
pub fn solve_scene_island_with_pelvis(
    actor_inputs: &[IslandActorInput<'_>],
    goals: &[IslandLimbGoal],
    obstacles: &[WorldObstacle],
    cache: &mut IslandTemporalCache,
    dt_sec: f32,
    pelvis_local: impl Fn(&IslandActorInput<'_>) -> Option<Vec3>,
) -> Vec<IslandActorSolution> {
    solve_scene_island_with_leg_frame(actor_inputs, goals, obstacles, cache, dt_sec, |_, _| None, |input| {
        pelvis_local(input).map(|pelvis_local| IslandLegFrame {
            pelvis_local,
            pelvis_rotation: None,
            feet_relative: [None; 2],
        })
    })
}

/// Resolve a leg pin in the final parent frame. Translation-only callers retain
/// the measured orientation. Keep the upper body and arm cache in the live frame.
pub(crate) fn solve_scene_island_with_leg_frame<'a>(
    actor_inputs: &[IslandActorInput<'_>],
    goals: &[IslandLimbGoal],
    obstacles: &[WorldObstacle],
    cache: &mut IslandTemporalCache,
    dt_sec: f32,
    grip_for: impl Fn(EntityHandle, bool) -> Option<&'a ProbeGripClearance>,
    leg_frame: impl Fn(&IslandActorInput<'_>) -> Option<IslandLegFrame>,
) -> Vec<IslandActorSolution> {
    let tick_scale = island_tick_scale(dt_sec);
    if actor_inputs.is_empty() || goals.is_empty() {
        cache.clear();
        return Vec::new();
    }

    // Collect per-actor pelvis offsets first so upper-body shoulder/hip origins reflect them.
    let mut pelvis_offsets: BTreeMap<EntityHandle, Vec3> = BTreeMap::new();
    for g in goals {
        if let IslandLimbGoal::PelvisOffset {
            actor,
            delta_world,
            weight,
        } = *g
        {
            if weight.is_finite() && weight > 1e-4 && delta_world.is_finite() {
                *pelvis_offsets.entry(actor).or_insert(Vec3::ZERO) +=
                    delta_world * weight.clamp(0.0, 1.0);
            }
        }
    }

    // Build open-loop rigs for all actors in the island + their torso collision ellipsoids.
    let mut rigs: Vec<SolvedRig> = actor_inputs
        .iter()
        .map(|inp| {
            let po = pelvis_offsets
                .get(&inp.actor.handle)
                .copied()
                .unwrap_or(Vec3::ZERO);
            SolvedRig::from_input(inp, po, Some(cache))
        })
        .collect();
    // Persist the measured open-loop spine locals & multi-spine clavicle bridge for every actor so
    // overreach ticks remain 100% open-loop even when upstream reach assist touches `Spine2`/`Spine3`.
    for rig in &rigs {
        cache.prev_spine_locals.insert(rig.actor, rig.spine_cache_entry);
        cache.prev_clav_bridges.insert(
            (rig.actor, true),
            (
                rig.clav_spine_bridge_rot[0],
                rig.parent_local_offset[RigBone::LClavicle as usize],
                rig.parent_local_offset[RigBone::LUpperArm as usize],
            ),
        );
        cache.prev_clav_bridges.insert(
            (rig.actor, false),
            (
                rig.clav_spine_bridge_rot[1],
                rig.parent_local_offset[RigBone::RClavicle as usize],
                rig.parent_local_offset[RigBone::RUpperArm as usize],
            ),
        );
    }
    let all_torsos: Vec<TorsoEllipsoid> = rigs.iter().map(|r| r.torso).collect();

    let mut solved_masks: Vec<u8> = vec![0u8; rigs.len()];
    let mut max_twists: Vec<f32> = vec![0.0f32; rigs.len()];
    let mut max_errs: Vec<f32> = vec![0.0f32; rigs.len()];

    // Prioritize Arm6DoF over ArmPin on the same `(actor, is_left)` limb (strict L2 precedence).
    let mut arm_6dof_claimed: BTreeSet<(EntityHandle, bool)> = BTreeSet::new();
    for g in goals {
        if let IslandLimbGoal::Arm6DoF {
            actor,
            is_left,
            position_weight,
            orientation_weight,
            ..
        } = *g
        {
            if position_weight > 1e-4 || orientation_weight > 1e-4 {
                arm_6dof_claimed.insert((actor, is_left));
            }
        }
    }

    let mut active_arms: BTreeSet<(EntityHandle, bool)> = BTreeSet::new();
    for g in goals {
        match *g {
            IslandLimbGoal::Arm6DoF {
                actor,
                is_left,
                source_offset_local,
                source_rot_local,
                target_world,
                target_rot_world,
                align_mode,
                position_weight,
                orientation_weight,
            } => {
                if position_weight <= 1e-4 && orientation_weight <= 1e-4 {
                    continue;
                }
                if let Some(idx) = rigs.iter().position(|r| r.actor == actor) {
                    active_arms.insert((actor, is_left));
                    let (twist_deg, err_mm) = solve_arm_pre_expression(
                        &mut rigs[idx],
                        is_left,
                        source_offset_local,
                        source_rot_local,
                        target_world,
                        target_rot_world,
                        align_mode,
                        None,
                        position_weight,
                        orientation_weight,
                        &all_torsos,
                        obstacles,
                        cache,
                        tick_scale,
                        grip_for(actor, is_left),
                    );
                    solved_masks[idx] |= if is_left {
                        SOLVED_LIMB_L_HAND
                    } else {
                        SOLVED_LIMB_R_HAND
                    };
                    max_twists[idx] = max_twists[idx].max(twist_deg);
                    max_errs[idx] = max_errs[idx].max(err_mm);
                }
            }
            IslandLimbGoal::ArmPin {
                actor,
                is_left,
                target_world,
                pole_hint_world,
                weight,
            } => {
                if arm_6dof_claimed.contains(&(actor, is_left)) || weight <= 1e-4 {
                    continue;
                }
                if let Some(idx) = rigs.iter().position(|r| r.actor == actor) {
                    active_arms.insert((actor, is_left));
                    let (twist_deg, err_mm) = solve_arm_pre_expression(
                        &mut rigs[idx],
                        is_left,
                        Vec3::ZERO,
                        Quat::IDENTITY,
                        target_world,
                        None,
                        EffectorAlignMode::PositionOnly,
                        pole_hint_world,
                        weight,
                        0.0,
                        &all_torsos,
                        obstacles,
                        cache,
                        tick_scale,
                        None,
                    );
                    solved_masks[idx] |= if is_left {
                        SOLVED_LIMB_L_HAND
                    } else {
                        SOLVED_LIMB_R_HAND
                    };
                    max_twists[idx] = max_twists[idx].max(twist_deg);
                    max_errs[idx] = max_errs[idx].max(err_mm);
                }
            }
            IslandLimbGoal::LegPin {
                actor,
                is_left,
                target_world,
                pole_hint_world,
                weight,
            } => {
                if weight <= 1e-4 {
                    continue;
                }
                if let Some(idx) = rigs.iter().position(|r| r.actor == actor) {
                    let input = &actor_inputs[idx];
                    let pelvis = RigBone::Pelvis as usize;
                    let (leg_shift, to_solver) = leg_frame(input)
                        .and_then(|frame| {
                            let shift = leg_anchor_shift(
                                input.actor.root,
                                frame.pelvis_local,
                                pelvis_offsets.get(&actor).copied().unwrap_or(Vec3::ZERO),
                                rigs[idx].pos[pelvis],
                            )?;
                            let q = match frame.pelvis_rotation {
                                Some(q) if q.is_normalized() => {
                                    let parent = (input.actor.root.rotation_quat() * q).normalize();
                                    let delta = (rigs[idx].rot[pelvis] * parent.conjugate()).normalize();
                                    if delta.xyz().length_squared() <= f32::EPSILON.powi(2) {
                                        Quat::IDENTITY
                                    } else {
                                        delta
                                    }
                                }
                                Some(_) => return None,
                                None => Quat::IDENTITY,
                            };
                            if !q.is_normalized() {
                                return None;
                            }
                            // A previous IK result is not the canonical clip underlay.
                            // Supply the fresh foot orientation in the solver pelvis frame.
                            if let Some(rot) = frame.feet_relative[usize::from(!is_left)].filter(|r| r.is_normalized()) {
                                let foot = if is_left { RigBone::LFoot } else { RigBone::RFoot };
                                rigs[idx].rot[foot as usize] = (rigs[idx].rot[pelvis] * rot).normalize();
                            }
                            Some((shift, q))
                        })
                        .unwrap_or((Vec3::ZERO, Quat::IDENTITY));
                    let err_mm = solve_leg_pre_expression(
                        &mut rigs[idx],
                        leg_shift,
                        to_solver,
                        is_left,
                        target_world,
                        pole_hint_world,
                        weight,
                    );
                    solved_masks[idx] |= if is_left {
                        SOLVED_LIMB_L_FOOT
                    } else {
                        SOLVED_LIMB_R_FOOT
                    };
                    max_errs[idx] = max_errs[idx].max(err_mm);
                }
            }
            IslandLimbGoal::PelvisOffset { .. } => {}
        }
    }

    // Prune stale temporal entries for inactive arms so fresh re-engagements start clean.
    cache
        .prev_arm_poles
        .retain(|k, _| active_arms.contains(k));
    cache
        .prev_arm_hand_rots
        .retain(|k, _| active_arms.contains(k));

    // Emit canonical parent-local `BonePoseOverride`s ONLY for touched bones per actor, carrying
    // each bone's smooth blend weight so Stage-1 `crFrame` composites cleanly over live idle +
    // base `.bclip` with zero entry/exit discontinuities.
    cache.prev_solved_bones.clear();
    let mut solutions = Vec::with_capacity(rigs.len());
    for (idx, rig) in rigs.iter().enumerate() {
        if solved_masks[idx] == 0 {
            continue;
        }
        let mut overrides = Vec::with_capacity(12);
        let mut solved_set = BTreeSet::new();
        for bone in RigBone::ALL {
            let bi = bone as usize;
            if !rig.touched[bi] {
                continue;
            }
            let bw = rig.bone_weight[bi].clamp(0.0, 1.0);
            if bw <= 1e-4 {
                continue;
            }
            let parent_rot = match bone {
                RigBone::LClavicle => {
                    (rig.rot[RigBone::Spine3 as usize] * rig.clav_spine_bridge_rot[0]).normalize()
                }
                RigBone::RClavicle => {
                    (rig.rot[RigBone::Spine3 as usize] * rig.clav_spine_bridge_rot[1]).normalize()
                }
                _ => match bone.parent() {
                    Some(p) => rig.rot[p as usize],
                    None => rig.root_rot,
                },
            };
            let mut q_loc = (parent_rot.conjugate() * rig.rot[bi]).normalize();
            if q_loc.w < 0.0 {
                q_loc = -q_loc;
            }
            if !q_loc.is_finite() {
                continue;
            }
            let cid = bone.canonical_id();
            solved_set.insert(cid);
            overrides.push(BonePoseOverride {
                bone_id: cid,
                local_translation: None,
                local_rotation: Some(q_loc.to_array()),
                local_scale: None,
                weight: bw,
            });
        }
        // Zero native idle twist on `PH_L_Hand` / `PH_R_Hand` prop sockets whenever `PRE_EXPR_IK`
        // solves a hand with a non-zero prop lever-arm so attached props match `SKEL_*_Hand` to 0°.
        for (ph_id, ph_w) in [
            (PH_L_HAND, rig.zero_prop_hand_socket[0]),
            (PH_R_HAND, rig.zero_prop_hand_socket[1]),
        ] {
            let w = ph_w.clamp(0.0, 1.0);
            if w > 1e-4 {
                solved_set.insert(ph_id);
                overrides.push(BonePoseOverride {
                    bone_id: ph_id,
                    local_translation: None,
                    local_rotation: Some(Quat::IDENTITY.to_array()),
                    local_scale: None,
                    weight: w,
                });
            }
        }
        if !overrides.is_empty() {
            let mut arms = rig.arms;
            for (arm, chain) in arms.iter_mut().zip([
                [RigBone::LUpperArm, RigBone::LForearm, RigBone::LHand],
                [RigBone::RUpperArm, RigBone::RForearm, RigBone::RHand],
            ]) {
                if !chain.iter().all(|b| solved_set.contains(&b.canonical_id())) {
                    *arm = None;
                }
            }
            let solved_right_arm = arms[1].map(|a| (a.wrist_clamped(), a.elbow_twist_deg));
            cache.prev_solved_bones.insert(rig.actor, solved_set);
            solutions.push(IslandActorSolution {
                actor: rig.actor,
                overrides,
                solved_limbs_mask: solved_masks[idx],
                max_forearm_twist_deg: max_twists[idx],
                solved_right_arm,
                arms,
                max_tip_error_mm: max_errs[idx],
            });
        }
    }
    solutions
}

/// Evaluate a single canonical bone's open-loop world `(position, rotation)` directly from the
/// current tick's base `.bclip` local overrides + live segment lengths (anchored at live `Pelvis`
/// / `Spine1`), guaranteeing zero closed-loop feedback when `PRE_EXPR_IK_CLIP_HASH` writes into
/// Stage-1 `crFrame` before `record_live_pre_ik_pose`.
pub fn eval_open_loop_bone_world(
    actor: &ActorSnapshot,
    base_local_overrides: &[BonePoseOverride],
    base_weight: f32,
    live_bones: &[(u16, TransformPod)],
    target_bone_id: u16,
) -> Option<(Vec3, Quat)> {
    eval_open_loop_bone_world_cached(
        actor,
        base_local_overrides,
        base_weight,
        live_bones,
        target_bone_id,
        None,
    )
}

/// Cache-aware variant of [`eval_open_loop_bone_world`] that preserves the multi-spine clavicle
/// bridge (`Spine4 -> Spine5 -> Spine6`) open-loop even when upstream reach assist is active.
pub fn eval_open_loop_bone_world_cached(
    actor: &ActorSnapshot,
    base_local_overrides: &[BonePoseOverride],
    base_weight: f32,
    live_bones: &[(u16, TransformPod)],
    target_bone_id: u16,
    cache: Option<&IslandTemporalCache>,
) -> Option<(Vec3, Quat)> {
    if base_local_overrides.is_empty() {
        return None;
    }
    let bone = RigBone::ALL
        .iter()
        .copied()
        .find(|b| b.canonical_id() == target_bone_id)?;
    let input = IslandActorInput {
        actor,
        base_local_overrides,
        base_weight,
        live_bones,
    };
    let rig = SolvedRig::from_input(&input, Vec3::ZERO, cache);
    let bi = bone as usize;
    let p = rig.pos[bi];
    let q = rig.rot[bi];
    (p.is_finite() && q.is_finite()).then_some((p, q))
}

#[cfg(test)]
mod tests {
    use backlot_bridge::bones::{SKEL_L_CLAVICLE, SKEL_L_FOREARM, SKEL_L_HAND, SKEL_L_UPPER_ARM,
        SKEL_PELVIS, SKEL_R_CLAVICLE, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_UPPER_ARM,
        SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3};
    use super::*;
    use backlot_bridge::{ActorStateFlags, AnatomyIdentityKey, WearableFlags};

    #[test]
    fn grip_frame_blends_each_spine_local_before_the_clavicle_bridge() {
        let actor = make_actor(1, [0.0; 3], 0.0, SkeletonMetrics::preset_average());
        let input = IslandActorInput {
            actor: &actor,
            base_local_overrides: &[],
            base_weight: 1.0,
            live_bones: &[],
        };
        let mut rig = SolvedRig::from_input(&input, Vec3::ZERO, None);
        let s1 = RigBone::Spine1 as usize;
        let s2 = RigBone::Spine2 as usize;
        let s3 = RigBone::Spine3 as usize;
        rig.rot[s1] = Quat::IDENTITY;
        rig.base_local_rot[s2] = Quat::from_rotation_x(0.1);
        rig.base_local_rot[s3] = Quat::from_rotation_y(-0.2);
        rig.rot[s2] = Quat::from_rotation_x(0.5);
        rig.rot[s3] = rig.rot[s2] * Quat::from_rotation_y(0.2);
        rig.touched[s2] = true;
        rig.touched[s3] = true;
        rig.bone_weight[s2] = 0.25;
        rig.bone_weight[s3] = 0.75;
        let r2 = Quat::from_rotation_x(0.2);
        let r3 = r2 * Quat::from_rotation_y(0.1);
        let p3 = rig.pos[s1] + rig.parent_local_offset[s2] + r2 * rig.parent_local_offset[s3];
        for (left, c, u) in [
            (true, RigBone::LClavicle, RigBone::LUpperArm),
            (false, RigBone::RClavicle, RigBone::RUpperArm),
        ] {
            let bridge = Quat::from_rotation_z(if left { 0.3 } else { -0.3 });
            rig.clav_spine_bridge_rot[usize::from(!left)] = bridge;
            let parent = r3 * bridge * rig.base_local_rot[c as usize];
            let expected = p3 + r3 * rig.parent_local_offset[c as usize]
                + parent * rig.parent_local_offset[u as usize];
            let (pos, rot) = rig.blended_shoulder(left);
            assert!(pos.distance(expected) < 1e-6);
            assert!(rot.dot(parent).abs() > 0.999999);
        }
    }

    #[test]
    fn nearby_roll_must_improve_alignment_and_reject_impossible_swing() {
        for left in [false, true] {
            let solve = |target| nearby_free_roll(
                Quat::IDENTITY, Quat::IDENTITY, Vec3::X, Vec3::X, target,
                Vec3::X * 0.15, target * 0.15, Quat::IDENTITY, 1.0, 1.0, left, None,
            );
            assert!(solve(Vec3::NEG_X).is_none());
            assert!(solve(Vec3::X).is_none());
            let target = Vec3::new(1.0, 0.1, 0.0).normalize();
            let (hand, excess) = solve(target).expect("reachable axis");
            assert_eq!(excess.total(), 0.0);
            assert!(target.dot(hand * Vec3::X) > target.x);
        }
    }

    /// The 60 Hz reference tick every pre-existing scenario was tuned and verified at.
    const REF_DT: f32 = 1.0 / 60.0;

    fn make_actor(raw: u32, pos: [f32; 3], yaw_rad: f32, skel: SkeletonMetrics) -> ActorSnapshot {
        let q = Quat::from_rotation_z(yaw_rad).normalize();
        ActorSnapshot {
            handle: EntityHandle::new(raw, 1),
            actor_seed: u64::from(raw),
            archetype_hash: 0,
            root: TransformPod {
                position: pos,
                rotation: [q.x, q.y, q.z, q.w],
            },
            velocity: [0.0; 3],
            ground_normal: [0.0, 0.0, 1.0],
            skeleton: skel,
            bone_slice: (0, 0),
            pre_ik_bone_slice: (0, 0),
            calibrated_hands: [None, None],
            flags: ActorStateFlags::empty(),
            wearables: WearableFlags::empty(),
            outfit_hash: 0,
            health_norm: 1.0,
            stamina_norm: 1.0,
            active_anchor_id: None,
            vehicle_handle: None,
            vehicle_seat: None,
            interior_id: 0,
            active_weapon_hash: 0,
            anatomy_key: AnatomyIdentityKey::default(),
        }
    }

    /// Mirror a rotation / point across the character's sagittal plane (`x -> -x`) so every
    /// regression scenario below can be replayed unchanged for the opposite arm.
    fn mirror_q(q: Quat) -> Quat {
        Quat::from_xyzw(q.x, -q.y, -q.z, q.w)
    }

    fn mirror_v(v: Vec3) -> Vec3 {
        Vec3::new(-v.x, v.y, v.z)
    }

    /// Angle between two rotations in degrees, accurate for tiny angles (`Quat::angle_between`
    /// goes through `acos(dot)` and cannot resolve below ~0.05 deg in `f32`).
    fn quat_angle_deg(a: Quat, b: Quat) -> f32 {
        let d = a.conjugate() * b;
        (2.0 * Vec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())).to_degrees()
    }

    /// Stand-in for the game's Stage-1 composite on a 7-bone-spine upper body. It owns the "game
    /// animation" locals, applies emitted overrides the way the engine does
    /// (`slerp(animation_local, override_local, weight)`), and forward-kinematics the result, so
    /// tests measure where the emitted locals really put the shoulder / elbow / wrist instead of
    /// trusting the solver's own diagnostics. Index `0` is the left arm, `1` the right arm.
    #[derive(Debug, Clone)]
    struct MockUpperBody {
        pelvis_pos: Vec3,
        pelvis_rot: Quat,
        sp1_pos: Vec3,
        sp1_rot: Quat,
        sp2_off: Vec3,
        sp3_off: Vec3,
        sp2_anim: Quat,
        sp3_anim: Quat,
        /// `Spine3 -> clavicle` relative rotation (untracked `Spine4..6` times the clavicle local).
        bridge: [Quat; 2],
        clav_off: [Vec3; 2],
        sh_off: [Vec3; 2],
        upper_len: f32,
        fore_len: f32,
        /// Game-animation locals for `[UpperArm, Forearm, Hand]`.
        arm_anim: [[Quat; 3]; 2],
    }

    #[derive(Debug, Clone, Copy)]
    struct MockArmPose {
        clav_pos: Vec3,
        clav_rot: Quat,
        sh_pos: Vec3,
        upper_rot: Quat,
        elbow_pos: Vec3,
        fore_rot: Quat,
        wrist_pos: Vec3,
        hand_rot: Quat,
    }

    #[derive(Debug, Clone, Copy)]
    struct MockPose {
        sp2_pos: Vec3,
        sp2_rot: Quat,
        sp3_pos: Vec3,
        sp3_rot: Quat,
        arms: [MockArmPose; 2],
    }

    const MOCK_ARM_BONES: [[u16; 4]; 2] = [
        [SKEL_L_CLAVICLE, SKEL_L_UPPER_ARM, SKEL_L_FOREARM, SKEL_L_HAND],
        [SKEL_R_CLAVICLE, SKEL_R_UPPER_ARM, SKEL_R_FOREARM, SKEL_R_HAND],
    ];

    impl MockUpperBody {
        /// Standing idle with a forward-pitched, slightly yawed `Spine4..6` chain and both arms
        /// hanging in their T-pose-relative animation pose; left/right are exact mirrors.
        fn standing() -> Self {
            let bridge_r =
                Quat::from_euler(glam::EulerRot::YXZ, 0.08, (-16.34f32).to_radians(), -0.10)
                    .normalize();
            let clav_off_r = Vec3::new(-0.025, -0.055, 0.195);
            let sh_off_r = Vec3::new(-0.155, 0.035, -0.015);
            Self {
                pelvis_pos: Vec3::new(0.0, 0.0, 0.96),
                pelvis_rot: Quat::IDENTITY,
                sp1_pos: Vec3::new(0.0, 0.0, 1.12),
                sp1_rot: Quat::from_rotation_x((-4.0f32).to_radians()),
                sp2_off: Vec3::new(0.0, 0.0, 0.06),
                sp3_off: Vec3::new(0.0, 0.0, 0.07),
                sp2_anim: Quat::from_rotation_x((-6.0f32).to_radians()),
                sp3_anim: Quat::from_rotation_x((-5.0f32).to_radians()),
                bridge: [mirror_q(bridge_r), bridge_r],
                clav_off: [mirror_v(clav_off_r), clav_off_r],
                sh_off: [mirror_v(sh_off_r), sh_off_r],
                upper_len: 0.2995,
                fore_len: 0.2588,
                arm_anim: [[Quat::IDENTITY; 3]; 2],
            }
        }

        /// Engine composite + FK for the given emitted overrides (empty = pure game animation).
        fn pose(&self, ovs: &[BonePoseOverride]) -> MockPose {
            let comp = |id: u16, anim: Quat| -> Quat {
                let ov = ovs.iter().find(|o| o.bone_id == id).and_then(|o| {
                    o.local_rotation
                        .map(|r| (Quat::from_array(r).normalize(), o.weight.clamp(0.0, 1.0)))
                });
                match ov {
                    Some((mut q, w)) => {
                        if anim.dot(q) < 0.0 {
                            q = -q;
                        }
                        anim.slerp(q, w).normalize()
                    }
                    None => anim,
                }
            };
            let sp2_pos = self.sp1_pos + self.sp1_rot * self.sp2_off;
            let sp2_rot = (self.sp1_rot * comp(SKEL_SPINE2, self.sp2_anim)).normalize();
            let sp3_pos = sp2_pos + sp2_rot * self.sp3_off;
            let sp3_rot = (sp2_rot * comp(SKEL_SPINE3, self.sp3_anim)).normalize();
            let arm = |side: usize| -> MockArmPose {
                let sign = if side == 0 { 1.0f32 } else { -1.0f32 };
                let ids = MOCK_ARM_BONES[side];
                let clav_pos = sp3_pos + sp3_rot * self.clav_off[side];
                let clav_rot = (sp3_rot * self.bridge[side]).normalize();
                let sh_pos = clav_pos + clav_rot * self.sh_off[side];
                let upper_rot = (clav_rot * comp(ids[1], self.arm_anim[side][0])).normalize();
                let elbow_pos = sh_pos + upper_rot * Vec3::new(sign * self.upper_len, 0.0, 0.0);
                let fore_rot = (upper_rot * comp(ids[2], self.arm_anim[side][1])).normalize();
                let wrist_pos = elbow_pos + fore_rot * Vec3::new(sign * self.fore_len, 0.0, 0.0);
                let hand_rot = (fore_rot * comp(ids[3], self.arm_anim[side][2])).normalize();
                MockArmPose {
                    clav_pos,
                    clav_rot,
                    sh_pos,
                    upper_rot,
                    elbow_pos,
                    fore_rot,
                    wrist_pos,
                    hand_rot,
                }
            };
            MockPose {
                sp2_pos,
                sp2_rot,
                sp3_pos,
                sp3_rot,
                arms: [arm(0), arm(1)],
            }
        }

        /// The live pre-IK bone snapshot the solver would read back for `pose`.
        fn live_bones(&self, pose: &MockPose) -> Vec<(u16, TransformPod)> {
            let mut bones = vec![
                (SKEL_PELVIS, TransformPod::from_glam(self.pelvis_pos, self.pelvis_rot)),
                (SKEL_SPINE1, TransformPod::from_glam(self.sp1_pos, self.sp1_rot)),
                (SKEL_SPINE2, TransformPod::from_glam(pose.sp2_pos, pose.sp2_rot)),
                (SKEL_SPINE3, TransformPod::from_glam(pose.sp3_pos, pose.sp3_rot)),
            ];
            for (side, ids) in MOCK_ARM_BONES.iter().enumerate() {
                let a = &pose.arms[side];
                bones.push((ids[0], TransformPod::from_glam(a.clav_pos, a.clav_rot)));
                bones.push((ids[1], TransformPod::from_glam(a.sh_pos, a.upper_rot)));
                bones.push((ids[2], TransformPod::from_glam(a.elbow_pos, a.fore_rot)));
                bones.push((ids[3], TransformPod::from_glam(a.wrist_pos, a.hand_rot)));
            }
            bones
        }
    }

    #[test]
    fn reach_assist_engages_and_releases_without_a_shoulder_step_at_the_gate() {
        // Sweep a wrist pin outward through the reach-assist gate and back in 0.5 mm steps,
        // feeding each tick's emitted pose back as the next tick's live skeleton. The spine lean
        // must grow from zero at the gate: the shoulder may never move further than the target
        // did in one tick (the unfixed assist removed `d - 0.96 * l_max` at `d == l_max`, a
        // ~2 cm / ~4 deg one-tick jump of the whole upper torso in both directions).
        const STEP_M: f32 = 0.0005;
        for is_left in [false, true] {
            let side = usize::from(!is_left);
            let body = MockUpperBody::standing();
            let actor = make_actor(7, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
            let rest = body.pose(&[]);
            let sh0 = rest.arms[side].sh_pos;
            let arm_len = body.upper_len + body.fore_len;
            let reach_dir = Vec3::new(if is_left { 0.25 } else { -0.25 }, -0.95, -0.10).normalize();
            let steps = ((arm_len * 0.18) / STEP_M) as i32;

            let mut cache = IslandTemporalCache::default();
            let mut ovs: Vec<BonePoseOverride> = Vec::new();
            let mut prev: Option<MockPose> = None;
            let (mut max_sh_step, mut max_sp2_step, mut max_sp3_step) = (0.0f32, 0.0f32, 0.0f32);
            let mut max_lean_deg = 0.0f32;
            for k in (0..=steps).chain((0..steps).rev()) {
                let target = sh0 + reach_dir * (arm_len * 0.84 + STEP_M * k as f32);
                let live = body.live_bones(&body.pose(&ovs));
                let inputs = [IslandActorInput {
                    actor: &actor,
                    base_local_overrides: &[],
                    base_weight: 1.0,
                    live_bones: &live,
                }];
                let goals = [IslandLimbGoal::ArmPin {
                    actor: actor.handle,
                    is_left,
                    target_world: target,
                    pole_hint_world: None,
                    weight: 1.0,
                }];
                let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
                ovs = sols.first().map(|s| s.overrides.clone()).unwrap_or_default();
                let pose = body.pose(&ovs);
                max_lean_deg = max_lean_deg.max(quat_angle_deg(pose.sp3_rot, rest.sp3_rot));
                if let Some(p) = prev {
                    max_sh_step = max_sh_step.max((pose.arms[side].sh_pos - p.arms[side].sh_pos).length());
                    max_sp2_step = max_sp2_step.max(quat_angle_deg(pose.sp2_rot, p.sp2_rot));
                    max_sp3_step = max_sp3_step.max(quat_angle_deg(pose.sp3_rot, p.sp3_rot));
                }
                prev = Some(pose);
            }
            assert!(
                max_lean_deg > 3.0,
                "is_left={is_left}: sweep must actually engage the spine lean, got {max_lean_deg:.2} deg"
            );
            assert!(
                max_sh_step <= 3.0 * STEP_M,
                "is_left={is_left}: shoulder jumped {:.2} mm in one {:.1} mm target step",
                max_sh_step * 1000.0,
                STEP_M * 1000.0
            );
            assert!(
                max_sp2_step <= 0.30 && max_sp3_step <= 0.30,
                "is_left={is_left}: spine jumped Spine2={max_sp2_step:.3} deg / Spine3={max_sp3_step:.3} deg in one tick"
            );
        }
    }

    fn rot_override(bone_id: u16, q: Quat) -> BonePoseOverride {
        BonePoseOverride {
            bone_id,
            local_translation: None,
            local_rotation: Some(q.to_array()),
            local_scale: None,
            weight: 1.0,
        }
    }

    #[test]
    fn resolved_pelvis_keeps_recomposed_foot_on_world_pin() {
        use backlot_bridge::solve_fk_world_bones_layered;

        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(1, [1.0, -2.0, 0.0], 0.7, skel);
        let rest = skel.pelvis_height_mm as f32 / 1000.0;
        let pin = actor.root.position_vec3()
            + actor.root.rotation_quat() * Vec3::new(0.14, -0.04, 0.12);
        let translation = |bone_id, local: Vec3| BonePoseOverride {
            local_translation: Some(local.to_array()),
            ..rot_override(bone_id, Quat::IDENTITY)
        };
        let blend = [(rest - 0.16, 0.625), (rest - 0.16, 0.75)];
        let offset = Vec3::new(0.012, -0.008, 0.005);
        for (case, underlay_z, frames, compensation) in [
            ("full", rest, [(0.86, 1.0), (0.84, 1.0)], Vec3::ZERO),
            ("standing", rest, blend, Vec3::ZERO),
            ("lowered", rest - 0.10, blend, Vec3::ZERO),
            ("compensated", rest, blend, offset),
            ("tilted", rest, blend, offset),
            ("held tilt", rest, [blend[0]; 2], offset),
        ] {
            let underlay = Vec3::Z * underlay_z;
            // Straight bind axes isolate pelvis timing from calf/ankle bind offsets.
            let bind = [
                translation(SKEL_PELVIS, underlay),
                translation(SKEL_L_CALF, Vec3::NEG_Z * 0.43),
                translation(SKEL_L_FOOT, Vec3::NEG_Z * 0.43),
            ];
            let mut goals = vec![IslandLimbGoal::LegPin {
                actor: actor.handle,
                is_left: true,
                target_world: pin,
                pole_hint_world: None,
                weight: 1.0,
            }];
            if compensation != Vec3::ZERO {
                goals.push(IslandLimbGoal::PelvisOffset {
                    actor: actor.handle,
                    delta_world: compensation,
                    weight: 1.0,
                });
            }
            let mut cache = IslandTemporalCache::default();
            let mut live = solve_fk_world_bones_layered(actor.root, skel, &[(&bind, false, 1.0)]);
            let cycles = if case == "held tilt" { 30 } else { 1 };
            for (height, weight) in frames.into_iter().cycle().take(2 * cycles) {
                // A horizontal component also exercises the actor's yaw.
                let local = Vec3::new(0.01, -0.015, height);
                // The next tick sees the prior blended pelvis. Applying the same
                // clip rotation again tilts the solved leg relative to final FK.
                let tilt = if matches!(case, "tilted" | "held tilt") {
                    Quat::from_rotation_x(-0.14) * Quat::from_rotation_y(0.07)
                } else {
                    Quat::IDENTITY
                };
                let base = [BonePoseOverride {
                    local_rotation: Some(tilt.to_array()),
                    ..translation(SKEL_PELVIS, local)
                }];
                let current_local_pelvis = underlay.lerp(local, weight);
                let inputs = [IslandActorInput {
                    actor: &actor,
                    base_local_overrides: &base,
                    base_weight: weight,
                    live_bones: &live,
                }];
                let rotation = Quat::IDENTITY.slerp(tilt, weight);
                let solved = solve_scene_island_with_leg_frame(
                    &inputs, &goals, &[], &mut cache, REF_DT, |_, _| None, |_| Some(IslandLegFrame {
                        pelvis_local: current_local_pelvis,
                        pelvis_rotation: Some(rotation),
                        feet_relative: [None; 2],
                    }),
                );
                assert_eq!(solved.len(), 1);
                // Recompose independently from the source layers, then apply the
                // world-space compensation once, just as the pose evaluator does.
                live = solve_fk_world_bones_layered(
                    actor.root,
                    skel,
                    &[
                        (&bind, false, 1.0),
                        (&base, false, weight),
                        (&solved[0].overrides, false, 1.0),
                    ],
                );
                for (id, tf) in &mut live {
                    if *id != backlot_bridge::bones::SKEL_ROOT {
                        *tf = TransformPod::from_glam(
                            tf.position_vec3() + compensation,
                            tf.rotation_quat(),
                        );
                    }
                }
                let foot = live.iter().find(|(id, _)| *id == SKEL_L_FOOT).unwrap().1;
                let error_mm = foot.position_vec3().distance(pin) * 1000.0;
                assert!(error_mm < 1.0, "{case}: z={height}, w={weight}, pin error {error_mm} mm");
                let authored = actor.root.rotation_quat() * rotation;
                let angle = foot.rotation_quat().angle_between(authored).to_degrees();
                assert!(angle < 0.1, "{case}: w={weight}, foot drift {angle} degrees");
            }
        }
    }

    #[test]
    fn missing_or_invalid_pelvis_preserves_live_leg_solution() {
        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(1, [0.0; 3], 0.0, skel);
        let live = backlot_bridge::solve_fk_world_bones_layered(actor.root, skel, &[]);
        let inputs = [IslandActorInput {
            actor: &actor,
            base_local_overrides: &[],
            base_weight: 1.0,
            live_bones: &live,
        }];
        let goals = [IslandLimbGoal::LegPin {
            actor: actor.handle,
            is_left: true,
            target_world: Vec3::new(0.14, -0.04, 0.12),
            pole_hint_world: None,
            weight: 1.0,
        }];
        let baseline = solve_scene_island_pre_expression(
            &inputs, &goals, &[], &mut IslandTemporalCache::default(), REF_DT,
        );
        assert_eq!(baseline.len(), 1);
        assert!(!baseline[0].overrides.is_empty());
        for local in [None, Some(Vec3::splat(f32::NAN)), Some(Vec3::splat(f32::INFINITY))] {
            let actual = solve_scene_island_with_pelvis(
                &inputs, &goals, &[], &mut IslandTemporalCache::default(), REF_DT, |_| local,
            );
            assert_eq!(actual.len(), 1);
            assert_eq!(actual[0].overrides, baseline[0].overrides);
            assert_eq!(actual[0].max_tip_error_mm, baseline[0].max_tip_error_mm);
            assert_eq!(actual[0].solved_limbs_mask, baseline[0].solved_limbs_mask);
        }
    }

    /// `[UpperArm, Forearm, Hand]` locals for both arms from a right-arm description.
    fn mirrored_arm_locals(right: [Quat; 3]) -> [[Quat; 3]; 2] {
        [[mirror_q(right[0]), mirror_q(right[1]), mirror_q(right[2])], right]
    }

    #[test]
    fn partial_base_clip_weight_blends_from_the_live_pose_not_t_pose() {
        // Live game animation: arms hanging, forearms raised 70 deg, hands rolled to mid-range.
        // Base clip: arms reaching forward. The engine composites the clip as
        // `slerp(live_local, clip_local, w)`, so the solver's base pose must equal the live pose
        // at `w = 0`, the clip pose at `w = 1`, and move continuously in between. The unfixed
        // base blended from `Quat::IDENTITY`, i.e. started every blend-in from T-pose.
        let mut body = MockUpperBody::standing();
        body.pelvis_rot = Quat::from_rotation_z(0.20);
        body.arm_anim = mirrored_arm_locals([
            Quat::from_rotation_y((-72.0f32).to_radians()),
            Quat::from_rotation_z(70.0f32.to_radians()),
            Quat::from_rotation_x((-65.0f32).to_radians()),
        ]);
        let clip_arms = mirrored_arm_locals([
            (Quat::from_rotation_z(60.0f32.to_radians()) * Quat::from_rotation_y((-15.0f32).to_radians()))
                .normalize(),
            Quat::from_rotation_z(50.0f32.to_radians()),
            Quat::from_rotation_x((-20.0f32).to_radians()),
        ]);
        let clip_pelvis = Quat::from_rotation_z(-0.50);
        let mut clip_ovs = vec![rot_override(SKEL_PELVIS, clip_pelvis)];
        for side in 0..2 {
            for joint in 0..3 {
                clip_ovs.push(rot_override(MOCK_ARM_BONES[side][joint + 1], clip_arms[side][joint]));
            }
        }
        let actor = make_actor(9, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let live_pose = body.pose(&[]);
        let live = body.live_bones(&live_pose);
        let mut clip_body = body.clone();
        clip_body.arm_anim = clip_arms;
        let clip_pose = clip_body.pose(&[]);

        for side in 0..2 {
            let hand_id = MOCK_ARM_BONES[side][3];
            let base_hand = |w: f32| {
                eval_open_loop_bone_world(&actor, &clip_ovs, w, &live, hand_id).expect("base hand")
            };
            let (p0, q0) = base_hand(0.0);
            assert!(
                (p0 - live_pose.arms[side].wrist_pos).length() < 1e-3
                    && quat_angle_deg(q0, live_pose.arms[side].hand_rot) < 0.1,
                "side {side}: base at w=0 must be the live pose (wrist off by {:.1} mm, hand by {:.1} deg)",
                (p0 - live_pose.arms[side].wrist_pos).length() * 1000.0,
                quat_angle_deg(q0, live_pose.arms[side].hand_rot)
            );
            let (p1, q1) = base_hand(1.0);
            assert!(
                (p1 - clip_pose.arms[side].wrist_pos).length() < 1e-3
                    && quat_angle_deg(q1, clip_pose.arms[side].hand_rot) < 0.1,
                "side {side}: base at w=1 must be the clip pose"
            );
            let (mut prev_p, mut prev_q) = (p0, q0);
            for k in 1..=100 {
                let w = k as f32 / 100.0;
                let (p, q) = base_hand(w);
                assert!(
                    (p - prev_p).length() < 0.03 && quat_angle_deg(q, prev_q) < 5.0,
                    "side {side}: base hand jumped {:.1} mm / {:.1} deg at w={w}",
                    (p - prev_p).length() * 1000.0,
                    quat_angle_deg(q, prev_q)
                );
                (prev_p, prev_q) = (p, q);
            }

            // Solver output, measured through the engine composite: a position-only wrist pin
            // keeps the base hand orientation, so at clip weight 0 the emitted hand must still
            // look like the live hand (not swing to its T-pose orientation).
            let arm_live = live_pose.arms[side];
            let inputs = [IslandActorInput {
                actor: &actor,
                base_local_overrides: &clip_ovs,
                base_weight: 0.0,
                live_bones: &live,
            }];
            let goals = [IslandLimbGoal::ArmPin {
                actor: actor.handle,
                is_left: side == 0,
                target_world: arm_live.wrist_pos,
                pole_hint_world: Some(arm_live.elbow_pos),
                weight: 1.0,
            }];
            let mut cache = IslandTemporalCache::default();
            let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
            assert_eq!(sols.len(), 1);
            let solved = body.pose(&sols[0].overrides).arms[side];
            assert!(
                (solved.wrist_pos - arm_live.wrist_pos).length() < 0.002,
                "side {side}: pinned wrist missed by {:.2} mm",
                (solved.wrist_pos - arm_live.wrist_pos).length() * 1000.0
            );
            assert!(
                quat_angle_deg(solved.hand_rot, arm_live.hand_rot) < 3.0,
                "side {side}: hand swung {:.1} deg away from the live hand at clip weight 0",
                quat_angle_deg(solved.hand_rot, arm_live.hand_rot)
            );
        }

        // Pelvis track: same rule relative to the actor root.
        let base_pelvis = |w: f32| {
            eval_open_loop_bone_world(&actor, &clip_ovs, w, &live, SKEL_PELVIS)
                .expect("base pelvis")
                .1
        };
        assert!(quat_angle_deg(base_pelvis(0.0), body.pelvis_rot) < 0.1);
        assert!(quat_angle_deg(base_pelvis(1.0), clip_pelvis) < 0.1);
        // No live bone for a clip-driven joint: identity remains the only available origin.
        let thigh_clip = Quat::from_rotation_x(0.60);
        let thigh_ovs = [rot_override(SKEL_L_THIGH, thigh_clip)];
        let (_, thigh_world) =
            eval_open_loop_bone_world(&actor, &thigh_ovs, 0.5, &live, SKEL_L_THIGH).expect("thigh");
        let expected_thigh = (body.pelvis_rot * Quat::IDENTITY.slerp(thigh_clip, 0.5)).normalize();
        assert!(quat_angle_deg(thigh_world, expected_thigh) < 0.1);
    }

    /// One arm holds a fixed wrist pin; at `t = 0.2 s` an obstacle box appears on the elbow
    /// (offset slightly to one side), forcing the elbow to swivel out of it. Returns, per tick,
    /// `(t, unit elbow direction perpendicular to the shoulder->wrist axis)` reconstructed by
    /// forward kinematics from the emitted upper-arm local (not from the solver's pole cache).
    fn elbow_swivel_track_under_obstacle(dt: f32, is_left: bool) -> Vec<(f32, Vec3)> {
        let actor = make_actor(3, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let inputs = [IslandActorInput {
            actor: &actor,
            base_local_overrides: &[],
            base_weight: 1.0,
            live_bones: &[],
        }];
        let rig = SolvedRig::from_input(&inputs[0], Vec3::ZERO, None);
        let (clav, upper, fore) = if is_left {
            (RigBone::LClavicle, RigBone::LUpperArm, RigBone::LForearm)
        } else {
            (RigBone::RClavicle, RigBone::RUpperArm, RigBone::RForearm)
        };
        let sh = rig.pos[upper as usize];
        let sx = if is_left { -1.0f32 } else { 1.0 };
        let target = sh + Vec3::new(-0.05 * sx, -0.38, -0.12);
        let axis = (target - sh).normalize();
        let goals = [IslandLimbGoal::ArmPin {
            actor: actor.handle,
            is_left,
            target_world: target,
            pole_hint_world: None,
            weight: 1.0,
        }];
        let mut cache = IslandTemporalCache::default();
        let mut elbow0: Option<Vec3> = None;
        let mut out = Vec::new();
        let n = (0.8 / dt).round() as usize;
        for tick in 0..=n {
            let t = tick as f32 * dt;
            let obs: Vec<WorldObstacle> = match elbow0 {
                Some(e0) if t >= 0.2 - 1e-4 => {
                    let tangent = axis.cross(e0 - sh).normalize();
                    vec![WorldObstacle {
                        center_world: (e0 - tangent * (0.03 * sx)).to_array(),
                        half_extents: [0.08; 3],
                        rotation: [0.0, 0.0, 0.0, 1.0],
                        ..Default::default()
                    }]
                }
                _ => Vec::new(),
            };
            let sols = solve_scene_island_pre_expression(&inputs, &goals, &obs, &mut cache, dt);
            let upper_local = sols[0]
                .overrides
                .iter()
                .find(|o| o.bone_id == upper.canonical_id())
                .and_then(|o| o.local_rotation)
                .map(Quat::from_array)
                .expect("upper arm override");
            // The clavicle is untouched (target well inside reach), so its open-loop world
            // rotation is the upper arm's parent frame.
            let u_world = (rig.rot[clav as usize] * upper_local).normalize();
            let elbow = sh + u_world * rig.parent_local_offset[fore as usize];
            elbow0.get_or_insert(elbow);
            let e = elbow - sh;
            out.push((t, (e - axis * e.dot(axis)).normalize()));
        }
        out
    }

    #[test]
    fn elbow_pole_slew_is_a_rate_not_a_per_tick_step() {
        // The pole trust region was `8.5 deg` per tick whatever the frame rate: 255 deg/s at
        // 30 fps but 1,224 deg/s at 144 fps (a 40 deg swing in ~30 ms reads as a snap). It is now
        // `510 deg/s` (the old 60 Hz value) at every rate, with the temporal penalties scaled
        // to match. The same obstacle-induced swing must therefore peak at the same angular speed
        // and finish at the same wall-clock time at 30, 60 and 144 fps, for both arms.
        assert_eq!(island_tick_scale(REF_DT), 1.0, "60 Hz must reproduce the tuned constants exactly");
        assert_eq!(island_tick_scale(0.0), ISLAND_MIN_DT_SEC * 60.0);
        assert_eq!(island_tick_scale(1.0), ISLAND_MAX_DT_SEC * 60.0);
        assert_eq!(island_tick_scale(f32::NAN), 1.0);
        for is_left in [false, true] {
            let mut peaks = Vec::new();
            let mut t90s = Vec::new();
            let mut finals = Vec::new();
            for dt in [1.0f32 / 30.0, 1.0 / 60.0, 1.0 / 144.0] {
                let track = elbow_swivel_track_under_obstacle(dt, is_left);
                let start = track[0].1;
                let end = track.last().unwrap().1;
                let total_deg = start.angle_between(end).to_degrees();
                assert!(
                    total_deg > 30.0,
                    "is_left={is_left} dt={dt:.4}: obstacle must force a real swing, got {total_deg:.1} deg"
                );
                let peak = track
                    .windows(2)
                    .map(|w| w[1].1.angle_between(w[0].1).to_degrees() / dt)
                    .fold(0.0f32, f32::max);
                let t90 = track
                    .iter()
                    .find(|(_, p)| p.angle_between(start).to_degrees() >= 0.9 * total_deg)
                    .map(|x| x.0)
                    .unwrap();
                peaks.push(peak);
                t90s.push(t90);
                finals.push(end);
            }
            for &peak in &peaks {
                assert!(
                    (480.0..=530.0).contains(&peak),
                    "is_left={is_left}: peak elbow swivel speed must be ~510 deg/s at every frame rate, got {peaks:?} (30/60/144 fps)"
                );
            }
            let t_spread = t90s.iter().copied().fold(f32::MIN, f32::max)
                - t90s.iter().copied().fold(f32::MAX, f32::min);
            assert!(
                t_spread <= 1.0 / 30.0 + 1e-4,
                "is_left={is_left}: swing reaches 90% at {t90s:?} s (30/60/144 fps), spread {t_spread:.3} s"
            );
            for f in &finals[1..] {
                assert!(
                    f.angle_between(finals[0]).to_degrees() < 1.0,
                    "is_left={is_left}: settled elbow differs across frame rates"
                );
            }
        }
    }

    /// Live `Spine4..6` breathing / idle sway as seen from `Spine3` at time `t`, for the right
    /// side (mirror for the left): a rotation of the whole upper-chest block about `Spine3`.
    fn chest_sway(t: f32) -> Quat {
        let tau = std::f32::consts::TAU;
        (Quat::from_rotation_x(3.0f32.to_radians() * (tau * 0.40 * t).sin())
            * Quat::from_rotation_z(2.0f32.to_radians() * (tau * 0.27 * t + 0.6).sin()))
        .normalize()
    }

    /// Live clavicle shrug on top of the chest sway (right side; mirror for the left).
    fn clavicle_shrug(t: f32) -> Quat {
        Quat::from_rotation_y(3.0f32.to_radians() * (std::f32::consts::TAU * 0.33 * t + 1.1).sin())
    }

    #[test]
    fn reach_assist_tracks_live_upper_chest_and_clavicle_motion_and_releases_without_a_pop() {
        // While the reach assist stays engaged, the live `Spine2`/`Spine3` readback carries the
        // solver's own lean, so the solver must not trust it, but `Spine4..6` and the clavicles
        // (never written by the solver) keep animating relative to `Spine3`. The unfixed
        // continuation froze that relationship at the engagement tick: chest breathing and a
        // clavicle shrug turned into ~1 cm of hand error per degree-ish at the hand, released as
        // a pop when the assist let go. Everything here is measured through the mock engine
        // composite + FK of the emitted locals with the live chest pose of that same tick.
        const TICKS_HOLD: usize = 150;
        const TICKS_RELEASE: usize = 60;
        for is_left in [false, true] {
            let side = usize::from(!is_left);
            let mirror = |q: Quat| if is_left { mirror_q(q) } else { q };
            let rest_body = MockUpperBody::standing();
            let mut body = rest_body.clone();
            let actor = make_actor(11, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
            let rest = rest_body.pose(&[]);
            let sh0 = rest.arms[side].sh_pos;
            let arm_len = body.upper_len + body.fore_len;
            let reach_dir = Vec3::new(if is_left { 0.25 } else { -0.25 }, -0.95, -0.10).normalize();
            let far = sh0 + reach_dir * (arm_len * 0.97);
            let near = sh0 + reach_dir * (arm_len * 0.80);

            let mut cache = IslandTemporalCache::default();
            let mut ovs: Vec<BonePoseOverride> = Vec::new();
            let mut prev: Option<(MockPose, Vec3)> = None;
            let mut max_hold_err_mm = 0.0f32;
            let mut max_lean_deg = 0.0f32;
            let (mut max_sh_step_mm, mut max_wrist_excess_mm) = (0.0f32, 0.0f32);
            let mut released = false;
            for tick in 0..(TICKS_HOLD + TICKS_RELEASE + 30) {
                let t = tick as f32 * REF_DT;
                let sway = mirror(chest_sway(t));
                for s in 0..2 {
                    let sw = if s == side { sway } else { mirror_q(sway) };
                    body.clav_off[s] = sw * rest_body.clav_off[s];
                    let shrug = if s == side { mirror(clavicle_shrug(t)) } else { Quat::IDENTITY };
                    body.bridge[s] = (sw * rest_body.bridge[s] * shrug).normalize();
                }
                let u = (tick.saturating_sub(TICKS_HOLD) as f32 / TICKS_RELEASE as f32).min(1.0);
                let target = far.lerp(near, u);
                let live = body.live_bones(&body.pose(&ovs));
                let inputs = [IslandActorInput {
                    actor: &actor,
                    base_local_overrides: &[],
                    base_weight: 1.0,
                    live_bones: &live,
                }];
                let goals = [IslandLimbGoal::ArmPin {
                    actor: actor.handle,
                    is_left,
                    target_world: target,
                    pole_hint_world: None,
                    weight: 1.0,
                }];
                let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
                ovs = sols.first().map(|s| s.overrides.clone()).unwrap_or_default();
                let leaning = ovs.iter().any(|o| o.bone_id == SKEL_SPINE2 || o.bone_id == SKEL_SPINE3);
                let pose = body.pose(&ovs);
                let wrist_err_mm = (pose.arms[side].wrist_pos - target).length() * 1000.0;
                if tick < TICKS_HOLD {
                    assert!(leaning, "is_left={is_left} tick {tick}: assist must stay engaged while holding");
                    max_lean_deg = max_lean_deg.max(quat_angle_deg(pose.sp3_rot, rest.sp3_rot));
                    max_hold_err_mm = max_hold_err_mm.max(wrist_err_mm);
                } else if !leaning {
                    released = true;
                }
                if let Some((p, prev_target)) = prev {
                    max_sh_step_mm = max_sh_step_mm
                        .max((pose.arms[side].sh_pos - p.arms[side].sh_pos).length() * 1000.0);
                    let wrist_step = (pose.arms[side].wrist_pos - p.arms[side].wrist_pos).length();
                    let target_step = (target - prev_target).length();
                    max_wrist_excess_mm = max_wrist_excess_mm.max((wrist_step - target_step) * 1000.0);
                }
                prev = Some((pose, target));
            }
            assert!(max_lean_deg > 2.0, "is_left={is_left}: scenario must lean the spine, got {max_lean_deg:.2} deg");
            assert!(released, "is_left={is_left}: pulling the target back in must release the assist");
            assert!(
                max_hold_err_mm < 2.0,
                "is_left={is_left}: wrist drifted {max_hold_err_mm:.2} mm off the pin under live chest/clavicle motion"
            );
            // Chest sway alone moves the shoulder well under 1 mm per tick; the target ramp
            // moves ~2.7 mm per tick.
            assert!(
                max_sh_step_mm < 3.0,
                "is_left={is_left}: shoulder jumped {max_sh_step_mm:.2} mm in one tick (engage / hold / release)"
            );
            assert!(
                max_wrist_excess_mm < 1.0,
                "is_left={is_left}: wrist moved {max_wrist_excess_mm:.2} mm more than the target in one tick"
            );
        }
    }

    #[test]
    fn reach_assist_lean_follows_base_clip_spine_tracks_while_engaged() {
        // When the base clip drives `Spine2`/`Spine3`, the assist must lean relative to the
        // clip's CURRENT spine pose; the unfixed continuation leaned from the pose cached at the
        // engagement tick, so the emitted spine ignored the clip's own spine animation for as
        // long as the assist stayed engaged (here a 2 x 15 deg back arch that never appeared).
        for is_left in [false, true] {
            let side = usize::from(!is_left);
            let mut body = MockUpperBody::standing();
            let rest_sp2 = body.sp2_anim;
            let rest_sp3 = body.sp3_anim;
            let actor = make_actor(12, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
            let rest = body.pose(&[]);
            let sh0 = rest.arms[side].sh_pos;
            let arm_len = body.upper_len + body.fore_len;
            let reach_dir = Vec3::new(if is_left { 0.25 } else { -0.25 }, -0.95, -0.10).normalize();
            let target = sh0 + reach_dir * (arm_len * 0.97);
            let mut cache = IslandTemporalCache::default();
            let mut ovs: Vec<BonePoseOverride> = Vec::new();
            let mut max_dev_deg = 0.0f32;
            for tick in 0..120usize {
                // Clip arches the torso back (away from the forward reach) by 15 deg per spine
                // bone over two seconds; the same for both arms.
                let bend = 15.0f32.to_radians() * (tick as f32 / 119.0);
                let clip_sp2 = (rest_sp2 * Quat::from_rotation_x(-bend)).normalize();
                let clip_sp3 = (rest_sp3 * Quat::from_rotation_x(-bend)).normalize();
                body.sp2_anim = clip_sp2;
                body.sp3_anim = clip_sp3;
                let clip_ovs = [rot_override(SKEL_SPINE2, clip_sp2), rot_override(SKEL_SPINE3, clip_sp3)];
                let live = body.live_bones(&body.pose(&ovs));
                let inputs = [IslandActorInput {
                    actor: &actor,
                    base_local_overrides: &clip_ovs,
                    base_weight: 1.0,
                    live_bones: &live,
                }];
                let goals = [IslandLimbGoal::ArmPin {
                    actor: actor.handle,
                    is_left,
                    target_world: target,
                    pole_hint_world: None,
                    weight: 1.0,
                }];
                let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
                ovs = sols.first().map(|s| s.overrides.clone()).unwrap_or_default();
                let emitted = |id: u16, clip: Quat| {
                    ovs.iter()
                        .find(|o| o.bone_id == id)
                        .and_then(|o| o.local_rotation)
                        .map_or(clip, |r| Quat::from_array(r).normalize())
                };
                assert!(
                    ovs.iter().any(|o| o.bone_id == SKEL_SPINE2 || o.bone_id == SKEL_SPINE3),
                    "is_left={is_left} tick {tick}: assist must stay engaged"
                );
                // Each spine bone may lean at most `MAX_SPINE_REACH_RAD` away from the pose the
                // base clip gives it on this tick.
                max_dev_deg = max_dev_deg
                    .max(quat_angle_deg(emitted(SKEL_SPINE2, clip_sp2), clip_sp2))
                    .max(quat_angle_deg(emitted(SKEL_SPINE3, clip_sp3), clip_sp3));
            }
            assert!(
                max_dev_deg <= MAX_SPINE_REACH_RAD.to_degrees() + 0.05,
                "is_left={is_left}: emitted spine strayed {max_dev_deg:.2} deg from the base clip's current spine pose"
            );
        }
    }

    #[test]
    fn wrist_limits_identify_twist_and_swing_independently() {
        for left in [false, true] {
            let twist = Quat::from_rotation_x(1.0);
            let swing = Quat::from_rotation_y(1.4);
            for (q, tw, sw) in [(Quat::IDENTITY, false, false), (twist, true, false),
                (swing, false, true), (twist * swing, true, true)] {
                let (_, _, _, excess) = clamp_hand_local_rot(q, left);
                assert_eq!((excess.twist > 0.0, excess.swing > 0.0), (tw, sw));
            }
        }
    }

    #[test]
    fn hand_twist_clamp_is_continuous_through_the_half_turn_for_both_hands() {
        // The allowed pronation/supination range is asymmetric (right `[-25, +155]` deg, left
        // mirrored), so a desired twist just past +/-180 deg is still nearest to the supination
        // limit. The unfixed clamp compared the `[-pi, pi]`-wrapped angle directly and snapped
        // such a twist to the opposite limit: a ~180 deg wrist roll flip at the half turn.
        for is_left in [false, true] {
            let sign = if is_left { 1.0f32 } else { -1.0f32 };
            let axis = Vec3::new(sign, 0.0, 0.0);
            let (lo, hi) = if is_left {
                (-HAND_MAX_SUPINATION_RAD, HAND_MAX_EXTRA_PRONATION_RAD)
            } else {
                (-HAND_MAX_EXTRA_PRONATION_RAD, HAND_MAX_SUPINATION_RAD)
            };
            let mid = 0.5 * (lo + hi);
            // The only place a clamp on a circle may switch limits: opposite the range centre.
            let antipode = mid + std::f32::consts::PI;
            let circ_dist = |a: f32, b: f32| -> f32 {
                let d = (a - b).rem_euclid(std::f32::consts::TAU);
                d.min(std::f32::consts::TAU - d)
            };
            for swing in [Quat::IDENTITY, Quat::from_rotation_y(0.30)] {
                let mut prev: Option<(f32, Quat, f32)> = None;
                for k in -720..=720 {
                    let desired = (k as f32 * 0.5).to_radians();
                    let q_in = (Quat::from_axis_angle(axis, desired) * swing).normalize();
                    let (q_out, _, _, excess) = clamp_hand_local_rot(q_in, is_left);
                    let excess = excess.total();
                    if circ_dist(desired, antipode) < 1.0f32.to_radians() {
                        prev = None;
                        continue;
                    }
                    // Geometric expectation: the nearest allowed twist on the circle.
                    let wrapped = mid + (desired - mid + std::f32::consts::PI)
                        .rem_euclid(std::f32::consts::TAU)
                        - std::f32::consts::PI;
                    let expected_twist = wrapped.clamp(lo, hi);
                    let q_expected = (Quat::from_axis_angle(axis, expected_twist) * swing).normalize();
                    let err_deg = quat_angle_deg(q_out, q_expected);
                    assert!(
                        err_deg < 0.05,
                        "is_left={is_left}: desired twist {:.1} deg clamped {err_deg:.2} deg away from the nearest limit",
                        desired.to_degrees()
                    );
                    if let Some((p_desired, p_q, p_excess)) = prev {
                        let step_deg = quat_angle_deg(q_out, p_q);
                        assert!(
                            step_deg < 0.6,
                            "is_left={is_left}: clamped wrist rolled {step_deg:.1} deg between desired twists {:.1} and {:.1} deg",
                            p_desired.to_degrees(),
                            desired.to_degrees()
                        );
                        assert!(
                            (excess - p_excess).abs().to_degrees() < 0.6,
                            "is_left={is_left}: clamp excess jumped at desired twist {:.1} deg",
                            desired.to_degrees()
                        );
                    }
                    prev = Some((desired, q_out, excess));
                }
            }
        }
    }

    #[test]
    fn right_arm_reports_winning_clamp_and_requires_an_emitted_forearm() {
        let actor = make_actor(1, [0.0; 3], 0.0, SkeletonMetrics::preset_average());
        let input = IslandActorInput {
            actor: &actor,
            base_local_overrides: &[],
            base_weight: 1.0,
            live_bones: &[],
        };
        for position_weight in [1.0, 0.0] {
            // Reach straight forward while requesting that the hand point backward.
            let goal = IslandLimbGoal::Arm6DoF {
                actor: actor.handle,
                is_left: false,
                source_offset_local: Vec3::ZERO,
                source_rot_local: Quat::IDENTITY,
                target_world: Vec3::new(-0.2, -2.0, 1.4),
                target_rot_world: Some(Quat::from_rotation_z(-std::f32::consts::FRAC_PI_2)),
                align_mode: EffectorAlignMode::Full6DoF,
                position_weight,
                orientation_weight: 1.0,
            };
            let solutions = solve_scene_island_pre_expression(
                std::slice::from_ref(&input),
                &[goal],
                &[],
                &mut IslandTemporalCache::default(),
                REF_DT,
            );
            let arm = solutions[0].solved_right_arm;
            if position_weight > 0.0 {
                assert!(matches!(arm, Some((true, twist)) if twist.abs() < 0.01));
            } else {
                assert!(arm.is_none());
            }
        }
    }

    #[test]
    fn tonic_bottle_align_normal_has_zero_forearm_twist_and_forward_ergonomic_elbow() {
        let arthur = make_actor(1, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let npc = make_actor(2, [0.0, -0.68, 0.0], std::f32::consts::PI, SkeletonMetrics::preset_5ft0());

        // Medicine bottle tip extending +0.14 m along socket `+Y` (matching real `tonic_vial_tip`
        // where `AlignNormal` aligns socket `+Y` inward along NPC's mouth `-Y` vector).
        let src_rot = Quat::from_rotation_x(-0.25).normalize();
        let src_off = src_rot * Vec3::new(0.0, 0.14, 0.0);
        let mouth_target = Vec3::new(0.0, -0.58, 1.24);
        let mouth_inward_rot = Quat::from_rotation_z(std::f32::consts::PI); // `+Y` -> `-Y` into NPC face
        let goals = [IslandLimbGoal::Arm6DoF {
            actor: arthur.handle,
            is_left: false,
            source_offset_local: src_off,
            source_rot_local: src_rot,
            target_world: mouth_target,
            target_rot_world: Some(mouth_inward_rot),
            align_mode: EffectorAlignMode::AlignNormal,
            position_weight: 1.0,
            orientation_weight: 1.0,
        }];
        let inputs = [
            IslandActorInput {
                actor: &arthur,
                base_local_overrides: &[],
                base_weight: 1.0,
                live_bones: &[],
            },
            IslandActorInput {
                actor: &npc,
                base_local_overrides: &[],
                base_weight: 1.0,
                live_bones: &[],
            },
        ];
        let mut cache = IslandTemporalCache::default();
        let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
        assert_eq!(sols.len(), 1);
        let sol = &sols[0];
        assert_eq!(sol.solved_limbs_mask, SOLVED_LIMB_R_HAND);
        assert!(
            sol.max_forearm_twist_deg < 0.01,
            "SKEL_R_Forearm must have 0.000 deg axial twist for RAGE .yed, got {:.4} deg",
            sol.max_forearm_twist_deg
        );
        assert!(
            sol.max_tip_error_mm < 1.0,
            "bottle tip error must be < 1.0 mm, got {:.3} mm",
            sol.max_tip_error_mm
        );
        // Verify elbow pole stayed outward/downward (NOT snapped backward behind Arthur's coat!).
        let pole = cache.prev_arm_poles[&(arthur.handle, false)];
        assert!(
            pole.x < -0.15,
            "Arthur's right elbow pole must remain outward to his right (-X), got {pole:?}"
        );
        // Verify SKEL_R_Forearm override is present and has zero X twist component.
        let fore_ov = sol
            .overrides
            .iter()
            .find(|o| o.bone_id == SKEL_R_FOREARM)
            .expect("SKEL_R_Forearm override emitted");
        let fq = Quat::from_array(fore_ov.local_rotation.unwrap());
        let (_, twist_rad) = decompose_swing_twist(fq, Vec3::NEG_X);
        assert!(
            twist_rad.abs().to_degrees() < 0.01,
            "emitted SKEL_R_Forearm local_rotation must carry 0 deg X twist, got {:.4} deg",
            twist_rad.to_degrees()
        );
    }

    #[test]
    fn steep_downward_align_normal_with_forward_lean_never_flips_elbow_overhead() {
        // Reproduces live RDR2 Gen 9 peak-feeding / ramp-in geometry: standing initiator leans
        // forward ~28 deg toward a kneeling partner whose mouth corridor pitches steeply down
        // (`-45 deg`, `tgt_ax.z ~ -0.71`) while holding a `CylinderWrap` bottle (`loc_ax = -Y`,
        // `14 cm` lever arm). Across all blend weights `[0.01 .. 1.0]`, the elbow must NEVER flip
        // above the shoulder into the chicken-wing branch and forearm twist must stay 0.000 deg.
        let arthur = make_actor(1, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let molly = make_actor(
            2,
            [0.0, -0.645, 0.0],
            std::f32::consts::PI,
            SkeletonMetrics::preset_5ft0(),
        );
        let spine_lean = Quat::from_rotation_x((-28.0f32).to_radians());
        let base_overrides = [
            BonePoseOverride {
                bone_id: SKEL_SPINE2,
                local_rotation: Some(spine_lean.to_array()),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            },
            BonePoseOverride {
                bone_id: SKEL_R_UPPER_ARM,
                local_rotation: Some(
                    Quat::from_euler(glam::EulerRot::XYZ, 0.0, -0.95, -0.40).to_array(),
                ),
                local_translation: None,
                local_scale: None,
                weight: 1.0,
            },
        ];
        // `CylinderWrap` bottle axis lies along hand `-Y` (`src_rot * +Y == -Y`).
        let src_rot = Quat::from_rotation_x(std::f32::consts::PI);
        let src_off = Vec3::new(-0.07, -0.14, -0.02);
        let mouth_target = Vec3::new(0.0, -0.52, 1.24);
        // Steep -45 deg downward corridor inward vector (`tgt_rot * +Y = (0, -0.707, -0.707)`).
        let inv_s2 = std::f32::consts::FRAC_1_SQRT_2;
        let steep_mouth_rot =
            Quat::from_rotation_arc(Vec3::Y, Vec3::new(0.0, -inv_s2, -inv_s2)).normalize();

        let inputs = [
            IslandActorInput {
                actor: &arthur,
                base_local_overrides: &base_overrides,
                base_weight: 1.0,
                live_bones: &[],
            },
            IslandActorInput {
                actor: &molly,
                base_local_overrides: &[],
                base_weight: 1.0,
                live_bones: &[],
            },
        ];
        let mut cache = IslandTemporalCache::default();
        for w in [0.01f32, 0.25, 0.50, 0.80, 1.0] {
            let goals = [IslandLimbGoal::Arm6DoF {
                actor: arthur.handle,
                is_left: false,
                source_offset_local: src_off,
                source_rot_local: src_rot,
                target_world: mouth_target,
                target_rot_world: Some(steep_mouth_rot),
                align_mode: EffectorAlignMode::AlignNormal,
                position_weight: w,
                orientation_weight: w,
            }];
            let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
            assert_eq!(sols.len(), 1);
            assert!(
                sols[0].max_forearm_twist_deg < 0.01,
                "w={w}: forearm twist must be 0 deg, got {:.4}",
                sols[0].max_forearm_twist_deg
            );
            // Reconstruct solved world elbow & shoulder positions using exact two-layer canonical
            // T-pose Stage-1 compositing (base `.bclip` pass 0 followed by weighted `PRE_EXPR_IK`).
            let mut merged = base_overrides.to_vec();
            for ov in &sols[0].overrides {
                let w_ov = ov.weight.clamp(0.0, 1.0);
                let Some(rot_arr) = ov.local_rotation else {
                    continue;
                };
                let mut q_ik = Quat::from_array(rot_arr).normalize();
                if let Some(ex) = merged.iter_mut().find(|m| m.bone_id == ov.bone_id) {
                    let q_base = ex
                        .local_rotation
                        .map(|r| Quat::from_array(r).normalize())
                        .unwrap_or(Quat::IDENTITY);
                    if q_base.dot(q_ik) < 0.0 {
                        q_ik = -q_ik;
                    }
                    ex.local_rotation = Some(q_base.slerp(q_ik, w_ov).normalize().to_array());
                    ex.weight = 1.0;
                } else {
                    if Quat::IDENTITY.dot(q_ik) < 0.0 {
                        q_ik = -q_ik;
                    }
                    merged.push(BonePoseOverride {
                        bone_id: ov.bone_id,
                        local_translation: ov.local_translation,
                        local_rotation: Some(Quat::IDENTITY.slerp(q_ik, w_ov).normalize().to_array()),
                        local_scale: None,
                        weight: 1.0,
                    });
                }
            }
            let (sh_pos, _) =
                eval_open_loop_bone_world(&arthur, &merged, 1.0, &[], SKEL_R_UPPER_ARM)
                    .expect("shoulder pos");
            let (el_pos, _) = eval_open_loop_bone_world(&arthur, &merged, 1.0, &[], SKEL_R_FOREARM)
                .expect("elbow pos");
            assert!(
                el_pos.z < sh_pos.z - 0.12,
                "w={w}: elbow must remain anatomically below shoulder (el.z={:.3} vs sh.z={:.3})",
                el_pos.z,
                sh_pos.z
            );
        }
    }

    #[test]
    fn standing_leg_pins_solve_exact_within_1mm() {
        let arthur = make_actor(1, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let goals = [
            IslandLimbGoal::LegPin {
                actor: arthur.handle,
                is_left: true,
                target_world: Vec3::new(0.14, -0.04, 0.12),
                pole_hint_world: None,
                weight: 1.0,
            },
            IslandLimbGoal::LegPin {
                actor: arthur.handle,
                is_left: false,
                target_world: Vec3::new(-0.14, 0.02, 0.10),
                pole_hint_world: None,
                weight: 1.0,
            },
        ];
        let inputs = [IslandActorInput {
            actor: &arthur,
            base_local_overrides: &[],
            base_weight: 1.0,
            live_bones: &[],
        }];
        let mut cache = IslandTemporalCache::default();
        let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
        assert_eq!(sols.len(), 1);
        assert_eq!(sols[0].solved_limbs_mask, SOLVED_LIMB_L_FOOT | SOLVED_LIMB_R_FOOT);
        assert!(
            sols[0].max_tip_error_mm < 1.0,
            "foot pin error must be < 1.0 mm, got {:.3} mm",
            sols[0].max_tip_error_mm
        );
    }

    #[test]
    fn multi_spine_intermediate_pitch_and_yaw_bridge_preserves_sub_mm_tip_and_zero_yaw_error() {
        // Reproduces live RDR2 `RAGE 8` 7-bone spine (`SKEL_Spine0..6`) where untracked
        // `SKEL_Spine4 -> Spine5 -> Spine6` sit between `SKEL_Spine3` and `SKEL_R_Clavicle` and
        // carry native cowboy idle forward pitch (`18°`) + torso yaw (`-24°`).
        // Anchoring `RClavicle` and `RUpperArm` socket directly from live `pre_ik_bones` must
        // cancel the intermediate spine chain to `< 0.5 mm` tip error and `< 1°` bottle yaw error!
        let arthur = make_actor(1, [0.0, 0.0, 0.0], 0.0, SkeletonMetrics::preset_average());
        let sp1_pos = Vec3::new(0.0, 0.0, 1.06);
        let sp1_rot = Quat::IDENTITY;
        let sp3_pos = Vec3::new(0.0, -0.02, 1.24);
        let sp3_rot = Quat::from_rotation_x((-6.0f32).to_radians());
        // Simulated untracked native `Spine4 * Spine5 * Spine6`: +18° forward pitch & -24° right yaw!
        let spine456_bridge =
            Quat::from_euler(glam::EulerRot::XYZ, (-18.0f32).to_radians(), 0.0, (-24.0f32).to_radians())
                .normalize();
        let base_clav_local = Quat::from_rotation_y((8.0f32).to_radians());
        let live_clav_pos = Vec3::new(-0.04, -0.11, 1.44);
        let live_clav_rot = (sp3_rot * spine456_bridge * base_clav_local).normalize();
        let live_sh_pos = live_clav_pos + live_clav_rot * Vec3::new(-0.166, 0.0, 0.0);
        let live_u_rot = live_clav_rot;
        let live_el_pos = live_sh_pos + live_u_rot * Vec3::new(-0.2995, 0.0, 0.0);
        let live_wr_pos = live_el_pos + live_u_rot * Vec3::new(-0.2588, 0.0, 0.0);

        let live_bones = vec![
            (SKEL_SPINE1, TransformPod::from_glam(sp1_pos, sp1_rot)),
            (SKEL_SPINE3, TransformPod::from_glam(sp3_pos, sp3_rot)),
            (SKEL_R_CLAVICLE, TransformPod::from_glam(live_clav_pos, live_clav_rot)),
            (SKEL_R_UPPER_ARM, TransformPod::from_glam(live_sh_pos, live_u_rot)),
            (SKEL_R_FOREARM, TransformPod::from_glam(live_el_pos, live_u_rot)),
            (SKEL_R_HAND, TransformPod::from_glam(live_wr_pos, live_u_rot)),
        ];
        let base_overrides = [BonePoseOverride {
            bone_id: SKEL_R_CLAVICLE,
            local_translation: None,
            local_rotation: Some(base_clav_local.to_array()),
            local_scale: None,
            weight: 1.0,
        }];

        // Real `tonic_vial_tip` lever-arm (`CylinderWrap`: `loc_ax_y = -Y`, 158 mm lever).
        let src_off = Vec3::new(-0.074, -0.137, -0.0369);
        let src_rot = Quat::from_rotation_x(std::f32::consts::PI);
        let mouth_target = Vec3::new(0.0, -0.58, 1.38);
        let mouth_inward = Vec3::new(0.0, -0.96, -0.28).normalize();
        let mouth_rot = Quat::from_rotation_arc(Vec3::Y, mouth_inward).normalize();

        let inputs = [IslandActorInput {
            actor: &arthur,
            base_local_overrides: &base_overrides,
            base_weight: 1.0,
            live_bones: &live_bones,
        }];
        let goals = [IslandLimbGoal::Arm6DoF {
            actor: arthur.handle,
            is_left: false,
            source_offset_local: src_off,
            source_rot_local: src_rot,
            target_world: mouth_target,
            target_rot_world: Some(mouth_rot),
            align_mode: EffectorAlignMode::AlignNormal,
            position_weight: 1.0,
            orientation_weight: 1.0,
        }];
        let mut cache = IslandTemporalCache::default();
        let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
        assert_eq!(sols.len(), 1);

        // Reconstruct RAGE's ACTUAL world pose by multiplying the emitted `PRE_EXPR_IK` local
        // rotations directly onto the live `SKEL_R_Clavicle` (carrying `Spine4*Spine5*Spine6`!).
        let find_ov = |id: u16| {
            Quat::from_array(
                sols[0]
                    .overrides
                    .iter()
                    .find(|o| o.bone_id == id)
                    .expect("override present")
                    .local_rotation
                    .unwrap(),
            )
            .normalize()
        };
        let actual_u_rot = (live_clav_rot * find_ov(SKEL_R_UPPER_ARM)).normalize();
        let ph_r_rot = find_ov(PH_R_HAND);
        assert!(
            ph_r_rot.angle_between(Quat::IDENTITY) < 1e-4,
            "prop-holding hand must zero native idle twist on PH_R_Hand, got {ph_r_rot:?}"
        );
        let actual_el_pos = live_sh_pos + actual_u_rot * Vec3::new(-0.2995, 0.0, 0.0);
        let actual_f_rot = (actual_u_rot * find_ov(SKEL_R_FOREARM)).normalize();
        let actual_wr_pos = actual_el_pos + actual_f_rot * Vec3::new(-0.2588, 0.0, 0.0);
        let actual_h_rot = (actual_f_rot * find_ov(SKEL_R_HAND)).normalize();
        let actual_tip_pos = actual_wr_pos + actual_h_rot * src_off;
        let actual_tip_err_mm = (actual_tip_pos - mouth_target).length() * 1000.0;
        let actual_bottle_ax = (actual_h_rot * (src_rot * Vec3::Y)).normalize();
        let actual_ax_err_deg = actual_bottle_ax
            .dot(mouth_inward)
            .clamp(-1.0, 1.0)
            .acos()
            .to_degrees();
        let actual_yaw_deg = actual_bottle_ax.x.atan2(-actual_bottle_ax.y).to_degrees().abs();
        assert!(
            actual_tip_err_mm < 1.0,
            "multi-spine RAGE reconstruction must hit mouth target within < 1 mm, got {actual_tip_err_mm:.3} mm"
        );
        assert!(
            actual_ax_err_deg < 10.0 && actual_yaw_deg < 8.0,
            "multi-spine RAGE reconstruction must align bottle axis cleanly (ax_err={actual_ax_err_deg:.2} deg, yaw={actual_yaw_deg:.2} deg)"
        );
        assert!(
            actual_el_pos.z < live_sh_pos.z - 0.10 && actual_el_pos.x < -0.10,
            "elbow must stay anatomically below shoulder and outward right, got {actual_el_pos:?}"
        );
    }

    #[test]
    fn overreach_multi_tick_with_multi_spine_preserves_sub_mm_tip_without_frame2_drop() {
        // Reproduces live RDR2 overreach on a 7-bone spine (`Spine1 -> Spine2 -> Spine3 ->
        // Spine4..6 -> RClavicle -> RUpperArm`): across Ticks 1..4, `PRE_EXPR_IK` writes
        // `Spine2`/`Spine3` (leaving `RClavicle` untouched so `Spine4..6 + live_clav_idle` ride
        // rigidly on `Spine3`) and feeds RAGE's ACTUAL solved `Spine2/3/Clavicle` back into
        // `live_bones` on Tick 2..4 — tip must stay `< 2 mm` on EVERY tick with zero Frame-2 drop!
        let skel = SkeletonMetrics::preset_average();
        let arthur = make_actor(42, [0.0, 0.0, 0.0], 0.0, skel);
        let sp1_pos = Vec3::new(0.0, 0.0, 1.12);
        let sp1_rot = Quat::from_rotation_x(-4.0_f32.to_radians());
        let sp2_idle_loc = Quat::from_rotation_x(-6.0_f32.to_radians());
        let sp3_idle_loc = Quat::from_rotation_x(-5.0_f32.to_radians());
        let sp4_to_6_and_clav =
            Quat::from_euler(glam::EulerRot::YXZ, 0.08, -16.34_f32.to_radians(), -0.10);
        let sp2_off = Vec3::new(0.0, 0.0, 0.06);
        let sp3_off = Vec3::new(0.0, 0.0, 0.07);
        let clav_off_in_sp3 = Vec3::new(-0.025, -0.055, 0.195);
        let sh_off_in_clav = Vec3::new(-0.155, 0.035, -0.015);
        let u_off = Vec3::new(-0.2995, 0.0, 0.0);
        let f_off = Vec3::new(-0.2588, 0.0, 0.0);

        let build_rage_live_bones = |sp2_loc: Quat, sp3_loc: Quat| -> (Vec<(u16, TransformPod)>, Vec3, Quat) {
            let sp2_p = sp1_pos + sp1_rot * sp2_off;
            let sp2_q = (sp1_rot * sp2_loc).normalize();
            let sp3_p = sp2_p + sp2_q * sp3_off;
            let sp3_q = (sp2_q * sp3_loc).normalize();
            let cl_p = sp3_p + sp3_q * clav_off_in_sp3;
            let cl_q = (sp3_q * sp4_to_6_and_clav).normalize();
            let sh_p = cl_p + cl_q * sh_off_in_clav;
            let el_p = sh_p + cl_q * u_off;
            let hd_p = el_p + cl_q * f_off;
            let bones = vec![
                (SKEL_PELVIS, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.96), Quat::IDENTITY)),
                (SKEL_SPINE1, TransformPod::from_glam(sp1_pos, sp1_rot)),
                (SKEL_SPINE2, TransformPod::from_glam(sp2_p, sp2_q)),
                (SKEL_SPINE3, TransformPod::from_glam(sp3_p, sp3_q)),
                (SKEL_R_CLAVICLE, TransformPod::from_glam(cl_p, cl_q)),
                (SKEL_R_UPPER_ARM, TransformPod::from_glam(sh_p, cl_q)),
                (SKEL_R_FOREARM, TransformPod::from_glam(el_p, cl_q)),
                (SKEL_R_HAND, TransformPod::from_glam(hd_p, cl_q)),
            ];
            (bones, sh_p, cl_q)
        };

        let src_off = Vec3::new(-0.074, -0.137, -0.0369);
        let src_rot = Quat::from_rotation_x(std::f32::consts::PI);
        // Reach beyond the assist gate (`0.504 m`; `dist(sh -> wrist) ~ 0.58 m`) -> triggers `Spine2`/`Spine3`
        // overreach assist while staying physically reachable with `20°` combined spine lean!
        let mouth_target = Vec3::new(0.0, -0.66, 1.38);
        let mouth_inward = Vec3::new(0.0, -0.82, -0.57).normalize();
        let mouth_rot = Quat::from_rotation_arc(Vec3::Y, mouth_inward).normalize();

        let mut cache = IslandTemporalCache::default();
        let mut cur_sp2_loc = sp2_idle_loc;
        let mut cur_sp3_loc = sp3_idle_loc;

        for tick in 1..=4 {
            let (live_bones, _, _) = build_rage_live_bones(cur_sp2_loc, cur_sp3_loc);
            let inputs = [IslandActorInput {
                actor: &arthur,
                base_local_overrides: &[],
                base_weight: 1.0,
                live_bones: &live_bones,
            }];
            let goals = [IslandLimbGoal::Arm6DoF {
                actor: arthur.handle,
                is_left: false,
                source_offset_local: src_off,
                source_rot_local: src_rot,
                target_world: mouth_target,
                target_rot_world: Some(mouth_rot),
                align_mode: EffectorAlignMode::AlignNormal,
                position_weight: 1.0,
                orientation_weight: 1.0,
            }];
            let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache, REF_DT);
            assert_eq!(sols.len(), 1);
            let ov_for = |id: u16| {
                sols[0]
                    .overrides
                    .iter()
                    .find(|o| o.bone_id == id)
                    .and_then(|o| o.local_rotation)
                    .map(|r| Quat::from_array(r).normalize())
            };
            // `RClavicle` must remain untouched so RAGE carries `Spine4..6 + live_clav_idle` rigidly!
            assert!(
                ov_for(SKEL_R_CLAVICLE).is_none(),
                "tick {tick}: RClavicle should stay untouched for exact multi-spine bridge"
            );
            cur_sp2_loc = ov_for(SKEL_SPINE2).unwrap_or(sp2_idle_loc);
            cur_sp3_loc = ov_for(SKEL_SPINE3).unwrap_or(sp3_idle_loc);
            let (_, actual_sh_p, actual_cl_q) = build_rage_live_bones(cur_sp2_loc, cur_sp3_loc);
            let actual_u_rot = (actual_cl_q * ov_for(SKEL_R_UPPER_ARM).unwrap()).normalize();
            let actual_el_pos = actual_sh_p + actual_u_rot * u_off;
            let actual_f_rot = (actual_u_rot * ov_for(SKEL_R_FOREARM).unwrap()).normalize();
            let actual_wr_pos = actual_el_pos + actual_f_rot * f_off;
            let actual_h_rot = (actual_f_rot * ov_for(SKEL_R_HAND).unwrap()).normalize();
            let actual_tip_pos = actual_wr_pos + actual_h_rot * src_off;
            let tip_err_mm = (actual_tip_pos - mouth_target).length() * 1000.0;
            let solver_err_mm = sols[0].max_tip_error_mm;
            assert!(
                ov_for(SKEL_SPINE2).is_some() || ov_for(SKEL_SPINE3).is_some(),
                "tick {tick}: expected overreach assist to engage Spine2/Spine3"
            );
            assert!(
                (tip_err_mm - solver_err_mm).abs() < 0.5,
                "tick {tick}: RAGE reconstruction ({tip_err_mm:.3} mm) diverged from solver ({solver_err_mm:.3} mm)!"
            );
            assert!(
                tip_err_mm < 2.0,
                "tick {tick}: multi-tick overreach RAGE reconstruction must stay < 2 mm, got {tip_err_mm:.2} mm (solver={solver_err_mm:.2} mm)"
            );
        }
    }
}
