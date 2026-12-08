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
        SKEL_HEAD, SKEL_L_CALF, SKEL_L_CLAVICLE, SKEL_L_FOOT, SKEL_L_FOREARM, SKEL_L_HAND,
        SKEL_L_THIGH, SKEL_L_UPPER_ARM, SKEL_NECK_1, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_CLAVICLE,
        SKEL_R_FOOT, SKEL_R_FOREARM, SKEL_R_HAND, SKEL_R_THIGH, SKEL_R_UPPER_ARM, SKEL_SPINE0,
        SKEL_SPINE1, SKEL_SPINE2, SKEL_SPINE3,
    },
    ActorSnapshot, BonePoseOverride, EntityHandle, SkeletonMetrics, TransformPod, WorldObstacle,
};
use glam::{Mat3, Quat, Vec3};

use crate::ik::EffectorAlignMode;

/// Anatomical elbow flexion bounds (rad): `[2°, 145°]`.
const ELBOW_MIN_FLEX_RAD: f32 = 0.035;
const ELBOW_MAX_FLEX_RAD: f32 = 2.53;
/// Anatomical knee flexion bounds (rad): `[0°, 142°]`.
const KNEE_MIN_FLEX_RAD: f32 = 0.0;
const KNEE_MAX_FLEX_RAD: f32 = 2.48;
/// Maximum forearm pronation/supination routed onto `SKEL_*_Hand.rx` for `.yed` (`±85°`).
const HAND_MAX_PRONATION_RAD: f32 = 1.483_529_8;
/// Maximum anatomical wrist flexion/extension (`±68°`), ulnar deviation (`45°`), and radial
/// deviation (`28°`) in the pronated wrist's local frame (AAOS / Kapandji human limits).
const HAND_MAX_FLEX_RAD: f32 = 1.186_823_9;
const HAND_MAX_ULNAR_DEV_RAD: f32 = std::f32::consts::FRAC_PI_4;
const HAND_MAX_RADIAL_DEV_RAD: f32 = 0.488_692_2;
/// Maximum per-bone upstream spine lean for arm reach assist (`10°` per segment).
const MAX_SPINE_REACH_RAD: f32 = 0.174_532_92;
/// Maximum clavicle elevation/protraction for arm reach assist (`22°`).
const MAX_CLAVICLE_REACH_RAD: f32 = 0.383_972_44;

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
}

impl IslandTemporalCache {
    pub fn clear(&mut self) {
        self.prev_arm_poles.clear();
        self.prev_arm_hand_rots.clear();
        self.prev_solved_bones.clear();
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
        match self {
            Self::Pelvis => SKEL_PELVIS,
            Self::Spine0 => SKEL_SPINE0,
            Self::Spine1 => SKEL_SPINE1,
            Self::Spine2 => SKEL_SPINE2,
            Self::Spine3 => SKEL_SPINE3,
            Self::Neck => SKEL_NECK_1,
            Self::Head => SKEL_HEAD,
            Self::LClavicle => SKEL_L_CLAVICLE,
            Self::LUpperArm => SKEL_L_UPPER_ARM,
            Self::LForearm => SKEL_L_FOREARM,
            Self::LHand => SKEL_L_HAND,
            Self::RClavicle => SKEL_R_CLAVICLE,
            Self::RUpperArm => SKEL_R_UPPER_ARM,
            Self::RForearm => SKEL_R_FOREARM,
            Self::RHand => SKEL_R_HAND,
            Self::LThigh => SKEL_L_THIGH,
            Self::LCalf => SKEL_L_CALF,
            Self::LFoot => SKEL_L_FOOT,
            Self::RThigh => SKEL_R_THIGH,
            Self::RCalf => SKEL_R_CALF,
            Self::RFoot => SKEL_R_FOOT,
        }
    }

    const fn parent(self) -> Option<Self> {
        match self {
            Self::Pelvis => None,
            Self::Spine0 => Some(Self::Pelvis),
            Self::Spine1 => Some(Self::Spine0),
            Self::Spine2 => Some(Self::Spine1),
            Self::Spine3 => Some(Self::Spine2),
            Self::Neck => Some(Self::Spine3),
            Self::Head => Some(Self::Neck),
            Self::LClavicle | Self::RClavicle => Some(Self::Spine3),
            Self::LUpperArm => Some(Self::LClavicle),
            Self::LForearm => Some(Self::LUpperArm),
            Self::LHand => Some(Self::LForearm),
            Self::RUpperArm => Some(Self::RClavicle),
            Self::RForearm => Some(Self::RUpperArm),
            Self::RHand => Some(Self::RForearm),
            Self::LThigh | Self::RThigh => Some(Self::Pelvis),
            Self::LCalf => Some(Self::LThigh),
            Self::LFoot => Some(Self::LCalf),
            Self::RCalf => Some(Self::RThigh),
            Self::RFoot => Some(Self::RCalf),
        }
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
    pos: [Vec3; RIG_BONE_COUNT],
    rot: [Quat; RIG_BONE_COUNT],
    touched: [bool; RIG_BONE_COUNT],
    /// Per-bone blend weight `[0, 1]` emitted onto `BonePoseOverride::weight` so Stage-1 `crFrame`
    /// composites smoothly over live idle + base `.bclip` with zero entry/exit pops.
    bone_weight: [f32; RIG_BONE_COUNT],
    torso: TorsoEllipsoid,
}

impl SolvedRig {
    fn from_input(input: &IslandActorInput<'_>, pelvis_offset: Vec3) -> Self {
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
        let lookup_base_ov = |id: u16| -> Option<Quat> {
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
                            Quat::IDENTITY.slerp(qn, eff_w).normalize()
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
                    // never feed back across ticks; otherwise fall back to live relative rotation.
                    base_local[bi] = lookup_base_ov(bone.canonical_id())
                        .unwrap_or_else(|| (pq.conjugate() * cq).normalize());
                } else if let Some(ov_q) = lookup_base_ov(bone.canonical_id()) {
                    base_local[bi] = ov_q;
                }
            } else {
                // Pelvis
                base_local[bi] = lookup_base_ov(SKEL_PELVIS).unwrap_or_else(|| {
                    lookup_live(SKEL_PELVIS)
                        .map_or(Quat::IDENTITY, |(_, q)| (root_rot.conjugate() * q).normalize())
                });
            }
        }

        let pelvis_h = (f32::from(skel.pelvis_height_mm) / 1000.0).clamp(0.55, 1.25);
        let pelvis_pos = lookup_live(SKEL_PELVIS)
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
            pos: [Vec3::ZERO; RIG_BONE_COUNT],
            rot: [Quat::IDENTITY; RIG_BONE_COUNT],
            touched: [false; RIG_BONE_COUNT],
            bone_weight: [0.0; RIG_BONE_COUNT],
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
        };

        // Anchor pelvis & forward-propagate open-loop base rotations.
        rig.pos[RigBone::Pelvis as usize] = pelvis_pos;
        rig.rot[RigBone::Pelvis as usize] = (root_rot * base_local[RigBone::Pelvis as usize]).normalize();
        rig.propagate_fk_from_locals(&base_local);

        // If `live_bones` gives an exact untouched `SKEL_Spine1` anchor (when no pelvis offset is
        // shifting the spine), snap `Spine1` world transform to live `SKEL_Spine1` so upper-body
        // shoulder sockets match RAGE's live skeleton to `< 0.5 mm` even on leaning/kneeling frames!
        if pelvis_offset.length_squared() <= 1e-8 {
            if let Some((sp1_p, sp1_q)) = lookup_live(SKEL_SPINE1) {
                rig.pos[RigBone::Spine1 as usize] = sp1_p;
                rig.rot[RigBone::Spine1 as usize] = sp1_q;
                for bone in [
                    RigBone::Spine2,
                    RigBone::Spine3,
                    RigBone::Neck,
                    RigBone::Head,
                    RigBone::LClavicle,
                    RigBone::LUpperArm,
                    RigBone::LForearm,
                    RigBone::LHand,
                    RigBone::RClavicle,
                    RigBone::RUpperArm,
                    RigBone::RForearm,
                    RigBone::RHand,
                ] {
                    let bi = bone as usize;
                    let pi = bone.parent().unwrap() as usize;
                    rig.pos[bi] = rig.pos[pi] + rig.rot[pi] * rig.parent_local_offset[bi];
                    rig.rot[bi] = (rig.rot[pi] * base_local[bi]).normalize();
                }
            }
        }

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

    /// Recompute world positions of children from current `self.rot` preserving exact parent-child
    /// segment offsets (`parent_local_offset`).
    fn enforce_fk_from_world_rots(&mut self) {
        for bone in RigBone::ALL {
            let bi = bone as usize;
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

/// Project a local wrist quaternion (`SKEL_*_Hand` relative to `SKEL_*_Forearm`) into anatomical
/// human wrist & pronation/supination bounds. Forearm pronation/supination (`q_twist` around `X`)
/// happens upstream of the radiocarpal joint, so anatomical wrist flexion/extension (`±65°` around
/// `Y`) and radial/ulnar deviation (`±38°` around `Z`) are decomposed in the pronated wrist frame
/// (`q_loc = q_twist * q_swing_hand`). Returns `(clamped_local, twist_rad, swing_rad, excess_rad)`.
#[inline]
fn clamp_hand_local_rot(q_loc: Quat, is_left: bool) -> (Quat, f32, f32, f32) {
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
    let twist_clamped = twist_rad.clamp(-HAND_MAX_PRONATION_RAD, HAND_MAX_PRONATION_RAD);
    let twist_excess = (twist_rad - twist_clamped).abs();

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
        twist_clamped,
        clamped_sw_ang,
        twist_excess + swing_excess,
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

/// Coupled XPBD/PBIK upstream spine + clavicle reach assist (`Spine2 -> Spine3 -> Clavicle`)
/// engaged gently when `wrist_target` approaches/exceeds `92%` of arm length so shoulder joints
/// never hyper-extend or yank unnaturally.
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
        * 0.94;
    let sh0 = rig.pos[upper as usize];
    let dist0 = (wrist_target - sh0).length();
    if dist0 <= l_max || dist0 <= 1e-5 || blend_w <= 1e-4 {
        return;
    }

    let chain = [
        (RigBone::Spine2, MAX_SPINE_REACH_RAD, 0.30f32),
        (RigBone::Spine3, MAX_SPINE_REACH_RAD, 0.35f32),
        (clav, MAX_CLAVICLE_REACH_RAD, 0.55f32),
    ];

    for _ in 0..3 {
        let sh = rig.pos[upper as usize];
        let d = (wrist_target - sh).length();
        if d <= l_max || d <= 1e-5 {
            break;
        }
        let excess = (wrist_target - sh) * ((d - l_max * 0.96) / d) * blend_w;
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
            let cand_world = (q_step * rig.rot[bi]).normalize();
            let base_world = (rig.rot[pi] * rig.base_local_rot[bi]).normalize();
            let delta_from_base = (base_world.conjugate() * cand_world).normalize();
            let (ax, ang) = delta_from_base.to_axis_angle();
            let clamped_delta = if ang > max_rad && ang > 1e-5 {
                Quat::from_axis_angle(ax, max_rad)
            } else {
                delta_from_base
            };
            rig.rot[bi] = (base_world * clamped_delta).normalize();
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

    // Compute optimal hand orientation given a forearm orientation `f_rot`.
    // For `AlignNormal`, rotation `phi` around `target_ax` (the bottle/probe cylinder axis) is a
    // mathematically free DoF (`h_cand * loc_ax_y == target_ax` identically). Scoring candidates on
    // their **post-clamp** axis alignment error `axis_err` routes bottle tilt cleanly into native
    // `.yed` pronation/supination (`SKEL_*_Hand.rx`, `±85°`) and anatomical wrist flexion (`±68°`),
    // gracefully yielding to corridor soft-cone tolerance when `target_ax` is steep instead of
    // inverting the elbow above the shoulder.
    let compute_hand_rot = |f_rot: Quat| -> (Quat, f32, f32, f32, f32) {
        let eval_hand_candidate =
            |cand_world: Quat, desired_ax: Option<Vec3>| -> (f32, Quat, f32, f32, f32, f32) {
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
                    1.8 * d * d
                });
                let cost = 22.0 * axis_err * axis_err
                    + 2.5 * excess_rad * excess_rad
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
    let max_elbow_z = (tgt_dz_world - 0.10).clamp(-0.16, 0.08);
    const MAX_POLE_SLEW_RAD: f32 = 8.5 * (std::f32::consts::PI / 180.0);

    let solve_at_wrist =
        |wrist_tgt: Vec3| -> (Quat, Vec3, Quat, Vec3, Quat, Vec3) {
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

            let eval_psi = |psi_rad: f32| -> (f32, Quat, Vec3, Quat, Vec3, Quat, Vec3) {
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
                let u_twist_excess = (u_twist_rad.abs() - 0.55).max(0.0);
                let anatomy_cost = 300.0 * back_excess * back_excess
                    + 15.0 * back_excess
                    + 300.0 * cross_excess * cross_excess
                    + 15.0 * cross_excess
                    + 2400.0 * high_excess * high_excess
                    + 80.0 * high_excess
                    + 1.20 * u_twist_rad * u_twist_rad
                    + 45.0 * u_twist_excess * u_twist_excess;
                // 3. Soft ergonomic wrist + post-clamp axis alignment (strictly subordinate to
                //    Priority 1/2 so comfortable downward elbows yield gently within corridor cones).
                let axis_excess = (axis_err - 0.21).max(0.0);
                let wrist_cost = 1.4 * swing_rad * swing_rad
                    + 0.25 * twist_rad * twist_rad
                    + 4.5 * axis_err * axis_err
                    + 12.0 * axis_excess * axis_excess
                    + 2.0 * clamp_excess * clamp_excess;
                let comfort_cost = 0.85 * psi_rad * psi_rad;
                let temp_cost =
                    prev_pole.map_or(0.0, |pp| 18.0 * (1.0 - pole.dot(pp).clamp(-1.0, 1.0)));

                let total_cost = col_cost + anatomy_cost + wrist_cost + comfort_cost + temp_cost;
                (total_cost, u_rot, e_pos, f_rot, w_pos, h_rot, pole)
            };

            // Continuous physiological trust-region search when `prev_pole` exists (`<= 8.5°/tick`
            // = `510°/s` at 60 Hz), mathematically preventing single-frame branch teleports while
            // staying responsive; fresh engagements initialize strictly in the ergonomic downward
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
                let lo = (p0 - MAX_POLE_SLEW_RAD).max(-1.35);
                let hi = (p0 + MAX_POLE_SLEW_RAD).min(1.35);
                let mut b = eval_psi(p0);
                let mut b_psi = p0;
                for delta_deg in [-8.5f32, -5.5, -3.0, -1.2, 1.2, 3.0, 5.5, 8.5] {
                    let p_try = (p0 + delta_deg.to_radians()).clamp(lo, hi);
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
                for deg in [-35.0f32, -22.0, -10.0, 10.0, 22.0, 35.0, 50.0] {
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
                let s = step_deg.to_radians();
                for delta in [-s, s] {
                    let p_try = (best_psi + delta).clamp(psi_lo, psi_hi);
                    let cand = eval_psi(p_try);
                    if cand.0 < best.0 {
                        best = cand;
                        best_psi = p_try;
                    }
                }
            }
            (best.1, best.2, best.3, best.4, best.5, best.6)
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

    let (u_solved, _, f_solved, _, h_solved, best_pole) = solved;
    cache.prev_arm_poles.insert((rig.actor, is_left), best_pole);
    cache
        .prev_arm_hand_rots
        .insert((rig.actor, is_left), h_solved);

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
    rig.enforce_fk_from_world_rots();

    // Measure diagnostic invariants (forearm axial twist must be ~0.000°!).
    let (_, forearm_twist_rad) =
        decompose_swing_twist(u_solved.conjugate() * f_solved, Vec3::new(sign, 0.0, 0.0));
    let tip_pos = rig.pos[hi] + rig.rot[hi] * source_offset_local;
    let tip_err_mm = (tip_pos - target_world).length() * 1000.0;
    (forearm_twist_rad.abs().to_degrees(), tip_err_mm)
}

/// Solve one leg (`Thigh -> Calf -> Foot`) with strict 1-DoF knee flexion hinge (`0.000°` shin twist).
fn solve_leg_pre_expression(
    rig: &mut SolvedRig,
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

    let hip_pos = rig.pos[ti];
    let l1 = rig.parent_local_offset[ci].length().max(0.15);
    let l2 = rig.parent_local_offset[fi].length().max(0.15);
    let base_f = rig.rot[fi];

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

    (rig.pos[fi] - target_world).length() * 1000.0
}

/// Solve all coupled pre-expression IK goals for an active N-actor scene island and emit clean
/// canonical `BonePoseOverride` layers routed strictly into Stage-1 `crFrame` (BEFORE `.yed`).
pub fn solve_scene_island_pre_expression(
    actor_inputs: &[IslandActorInput<'_>],
    goals: &[IslandLimbGoal],
    obstacles: &[WorldObstacle],
    cache: &mut IslandTemporalCache,
) -> Vec<IslandActorSolution> {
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
            SolvedRig::from_input(inp, po)
        })
        .collect();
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
                    let err_mm = solve_leg_pre_expression(
                        &mut rigs[idx],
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
            let parent_rot = match bone.parent() {
                Some(p) => rig.rot[p as usize],
                None => rig.root_rot,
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
        if !overrides.is_empty() {
            cache.prev_solved_bones.insert(rig.actor, solved_set);
            solutions.push(IslandActorSolution {
                actor: rig.actor,
                overrides,
                solved_limbs_mask: solved_masks[idx],
                max_forearm_twist_deg: max_twists[idx],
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
    let rig = SolvedRig::from_input(&input, Vec3::ZERO);
    let bi = bone as usize;
    let p = rig.pos[bi];
    let q = rig.rot[bi];
    (p.is_finite() && q.is_finite()).then_some((p, q))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_bridge::{ActorStateFlags, AnatomyIdentityKey, WearableFlags};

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
        let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache);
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
            let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache);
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
        let sols = solve_scene_island_pre_expression(&inputs, &goals, &[], &mut cache);
        assert_eq!(sols.len(), 1);
        assert_eq!(sols[0].solved_limbs_mask, SOLVED_LIMB_L_FOOT | SOLVED_LIMB_R_FOOT);
        assert!(
            sols[0].max_tip_error_mm < 1.0,
            "foot pin error must be < 1.0 mm, got {:.3} mm",
            sols[0].max_tip_error_mm
        );
    }
}
