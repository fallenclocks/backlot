//! Spike 0.3 standalone prototype: Rigid-Body XPBD / PBIK Multi-Actor Interaction-Island Solver.
//!
//! Validates Epic #34 Gate 0 offline across all three complex scene archetypes and extreme body
//! proportions (`5'0" Skinny` <-> `6'5" Heavy`) using real RAGE 8 (`RDR2.exe`) Arthur skeleton
//! metrics from `.cache/qa/tonic_closeup_v7/rig_calibration.json` and Spike 0.2's empirically
//! verified `.yed` expression twist convention:
//! - `SKEL_*_Forearm` is a strict **1-DoF elbow flexion hinge** (`0°` axial twist);
//! - ALL forearm pronation / supination (`±85°`) lives on `SKEL_*_Hand.rx`, which RAGE's native
//!   `.yed` evaluator distributes cleanly across `RB_*_ForeArmRoll (50%)`, `RB_*_Wrist01 (99%)`,
//!   `RB_*_Wrist02 (50%)`, and `RB_*_Wrist03 (25%)` when injected pre-expression into `crFrame`.
//!
//! Architecture (Locked Decisions #5, #6, #9):
//! 1. Coupled Symmetric Gauss-Seidel Rigid-Body XPBD with physically scaled rotational inertia
//!    (`inv_I ~ k * inv_m / L^2`), linearized small-angle quaternion integration (zero inner-loop
//!    trig), and Long-Range Attachment (LRA) reach coupling across multi-actor chains.
//! 2. Unified obstacle OBB, arm-vs-torso self-collision, and inter-actor torso SDF push-out inside
//!    the same coupled loop.
//! 3. 1-step exact analytical terminal polish (`< 1 mm` on hard pins, OBB/torso-aware elbow pole,
//!    exact kneeling knee-pivot arc, and 3-segment curved corridor shaft alignment) BEFORE emitting
//!    parent-local quaternions for Stage-1 pre-expression `crFrame` injection.
//!
//! Coordinate convention (`z_up_rh`): `+X` character left, `-Y` character forward, `+Z` up.
//! Right-hand rule around `+X`: `+θ` tilts `+Z` toward `-Y` (forward) and `-Z` toward `+Y` (backward).
//!
//! Zero edits to `runner.rs`; zero per-tick heap allocations inside `solve_island()`.

use glam::{Mat3, Quat, Vec3};

/// Canonical rectovaginal septum clearance invariants (mm), matching `tools/blender/backlot_body_kit.py`.
pub const SEPTUM_MIN_REST_MM: f32 = 20.0;
pub const SEPTUM_MIN_DILATED_MM: f32 = 10.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum IslandBone {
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
    ShaftBase = 21,
    ShaftMid = 22,
    ShaftTip = 23,
}

pub const ISLAND_BONE_COUNT: usize = 24;

impl IslandBone {
    pub const ALL: [Self; ISLAND_BONE_COUNT] = [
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
        Self::ShaftBase,
        Self::ShaftMid,
        Self::ShaftTip,
    ];

    pub const fn parent(self) -> Option<Self> {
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
            Self::ShaftBase => Some(Self::Pelvis),
            Self::ShaftMid => Some(Self::ShaftBase),
            Self::ShaftTip => Some(Self::ShaftMid),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BodyBuildSpec {
    pub name: &'static str,
    pub height_scale: f32,
    pub girth_scale: f32,
    pub shoulder_scale: f32,
    pub hip_scale: f32,
    pub shaft_length_m: f32,
    pub shaft_radius_m: f32,
}

impl BodyBuildSpec {
    pub const SKINNY_5_0: Self = Self {
        name: "5'0\" Skinny",
        height_scale: 0.837,
        girth_scale: 0.78,
        shoulder_scale: 0.84,
        hip_scale: 1.02,
        shaft_length_m: 0.145,
        shaft_radius_m: 0.017,
    };
    pub const AVG_FEMALE_5_5: Self = Self {
        name: "5'5\" AvgFemale",
        height_scale: 0.907,
        girth_scale: 0.94,
        shoulder_scale: 0.88,
        hip_scale: 1.12,
        shaft_length_m: 0.155,
        shaft_radius_m: 0.018,
    };
    pub const ARTHUR_5_11: Self = Self {
        name: "5'11\" Arthur",
        height_scale: 1.000,
        girth_scale: 1.00,
        shoulder_scale: 1.00,
        hip_scale: 1.00,
        shaft_length_m: 0.165,
        shaft_radius_m: 0.019,
    };
    pub const TALL_ATHLETIC_6_2: Self = Self {
        name: "6'2\" Athletic",
        height_scale: 1.033,
        girth_scale: 1.08,
        shoulder_scale: 1.06,
        hip_scale: 0.98,
        shaft_length_m: 0.175,
        shaft_radius_m: 0.020,
    };
    pub const HEAVY_6_5: Self = Self {
        name: "6'5\" Heavy",
        height_scale: 1.075,
        girth_scale: 1.28,
        shoulder_scale: 1.12,
        hip_scale: 1.16,
        shaft_length_m: 0.185,
        shaft_radius_m: 0.021,
    };
    pub const MATRIX_5: [Self; 5] = [
        Self::SKINNY_5_0,
        Self::AVG_FEMALE_5_5,
        Self::ARTHUR_5_11,
        Self::TALL_ATHLETIC_6_2,
        Self::HEAVY_6_5,
    ];
}

#[derive(Debug, Clone, Copy)]
pub enum JointLimit {
    SwingTwist {
        twist_axis: Vec3,
        min_twist: f32,
        max_twist: f32,
        max_swing_a: f32,
        max_swing_b: f32,
    },
    /// Strict 1-DoF anatomical hinge (elbow / knee): ZERO axial twist, ZERO lateral wobble!
    Hinge {
        hinge_axis: Vec3,
        min_angle: f32,
        max_angle: f32,
    },
    Free,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorridorKind {
    Oral,
    Vaginal,
    Anal,
}

#[derive(Debug, Clone, Copy)]
pub struct LocalCorridorSpline {
    pub kind: CorridorKind,
    pub anchor_bone: IslandBone,
    pub p0: Vec3,
    pub p1: Vec3,
    pub p2: Vec3,
    pub p3: Vec3,
    pub rest_radius_m: f32,
    pub max_dilated_radius_m: f32,
}

impl LocalCorridorSpline {
    #[inline]
    pub fn sample_local(&self, t: f32) -> (Vec3, Vec3) {
        let u = t.clamp(0.0, 1.0);
        let om = 1.0 - u;
        let pos = self.p0 * (om * om * om)
            + self.p1 * (3.0 * om * om * u)
            + self.p2 * (3.0 * om * u * u)
            + self.p3 * (u * u * u);
        let deriv = (self.p1 - self.p0) * (3.0 * om * om)
            + (self.p2 - self.p1) * (6.0 * om * u)
            + (self.p3 - self.p2) * (3.0 * u * u);
        let tangent = deriv.try_normalize().unwrap_or(Vec3::Y);
        (pos, tangent)
    }

    pub fn arc_length_approx(&self) -> f32 {
        let mut len = 0.0f32;
        let mut prev = self.p0;
        for i in 1..=8 {
            let (p, _) = self.sample_local(i as f32 / 8.0);
            len += (p - prev).length();
            prev = p;
        }
        len.max(0.02)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WorldObb {
    pub center: Vec3,
    pub rotation: Quat,
    pub half_extents: Vec3,
}

impl WorldObb {
    #[inline]
    pub fn signed_distance_and_normal(&self, p_world: Vec3) -> (f32, Vec3) {
        let p_loc = self.rotation.conjugate() * (p_world - self.center);
        let q = p_loc.abs() - self.half_extents;
        let outside = q.max(Vec3::ZERO);
        let outside_len = outside.length();
        if outside_len > 1e-6 {
            let n_loc = Vec3::new(
                if q.x > 0.0 { p_loc.x.signum() * q.x } else { 0.0 },
                if q.y > 0.0 { p_loc.y.signum() * q.y } else { 0.0 },
                if q.z > 0.0 { p_loc.z.signum() * q.z } else { 0.0 },
            )
            .normalize_or_zero();
            (outside_len, (self.rotation * n_loc).normalize_or_zero())
        } else {
            let (dist, n_loc) = if q.z >= q.x && q.z >= q.y {
                (q.z, Vec3::new(0.0, 0.0, if p_loc.z >= 0.0 { 1.0 } else { -1.0 }))
            } else if q.y >= q.x {
                (q.y, Vec3::new(0.0, if p_loc.y >= 0.0 { 1.0 } else { -1.0 }, 0.0))
            } else {
                (q.x, Vec3::new(if p_loc.x >= 0.0 { 1.0 } else { -1.0 }, 0.0, 0.0))
            };
            (dist, (self.rotation * n_loc).normalize_or_zero())
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum IslandConstraint {
    WorldPin {
        actor: usize,
        bone: IslandBone,
        local_offset: Vec3,
        world_target: Vec3,
        compliance: f32,
        world_rot: Option<Quat>,
        rot_compliance: f32,
        exact_limb_polish: bool,
    },
    PairContact {
        actor_a: usize,
        bone_a: IslandBone,
        local_a: Vec3,
        actor_b: usize,
        bone_b: IslandBone,
        local_b: Vec3,
        target_distance: f32,
        compliance: f32,
        align_axes: Option<(Vec3, Vec3, f32)>,
        exact_arm_polish: bool,
    },
    CorridorTrack {
        actor_driver: usize,
        actor_receiver: usize,
        corridor: LocalCorridorSpline,
        depth_frac: f32,
        compliance: f32,
    },
    FloorSupport {
        actor: usize,
        bone: IslandBone,
        local_offset: Vec3,
        floor_z: f32,
        radius: f32,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct RigidBoneState {
    pub pos: Vec3,
    pub rot: Quat,
    pub parent_local_offset: Vec3,
    pub prior_local_rot: Quat,
    pub prior_stiffness: f32,
    pub inv_mass: f32,
    pub inv_inertia: f32,
    pub limit: JointLimit,
    pub capsule_radius: f32,
    pub local_tip: Vec3,
}

#[derive(Debug, Clone)]
pub struct IslandActor {
    pub build: BodyBuildSpec,
    pub root_pos: Vec3,
    pub root_yaw_rad: f32,
    pub has_shaft: bool,
    pub bones: [RigidBoneState; ISLAND_BONE_COUNT],
    pub mouth_local_on_head: Vec3,
    pub vaginal_corridor: LocalCorridorSpline,
    pub anal_corridor: LocalCorridorSpline,
    pub oral_corridor: LocalCorridorSpline,
}

impl IslandActor {
    pub fn from_build(
        build: BodyBuildSpec,
        root_pos: Vec3,
        root_yaw_rad: f32,
        has_shaft: bool,
    ) -> Self {
        let hs = build.height_scale;
        let gs = build.girth_scale;
        let ss = build.shoulder_scale;
        let hp = build.hip_scale;

        let mut bones = [RigidBoneState {
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            parent_local_offset: Vec3::ZERO,
            prior_local_rot: Quat::IDENTITY,
            prior_stiffness: 0.06,
            inv_mass: 1.0,
            inv_inertia: 18.0,
            limit: JointLimit::Free,
            capsule_radius: 0.045 * gs,
            local_tip: Vec3::ZERO,
        }; ISLAND_BONE_COUNT];

        let rot_inv = |inv_m: f32, len: f32, k: f32| -> f32 {
            let l = len.max(0.10);
            (inv_m * k / (l * l)).clamp(inv_m * 4.0, 220.0)
        };

        bones[IslandBone::Pelvis as usize] = RigidBoneState {
            pos: Vec3::new(0.0, 0.0, 0.960 * hs),
            rot: Quat::IDENTITY,
            parent_local_offset: Vec3::ZERO,
            prior_local_rot: Quat::IDENTITY,
            prior_stiffness: 0.12,
            inv_mass: 0.45,
            inv_inertia: 5.5,
            limit: JointLimit::Free,
            capsule_radius: 0.118 * gs,
            local_tip: Vec3::new(0.0, 0.0, 0.08 * hs),
        };

        let spine_dz = [0.115 * hs, 0.125 * hs, 0.130 * hs, 0.130 * hs];
        let spine_stiff = [0.10, 0.08, 0.07, 0.06];
        for (i, bone) in [
            IslandBone::Spine0,
            IslandBone::Spine1,
            IslandBone::Spine2,
            IslandBone::Spine3,
        ]
        .iter()
        .enumerate()
        {
            let im = 0.72 + 0.08 * i as f32;
            bones[*bone as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(0.0, 0.0, spine_dz[i]),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: spine_stiff[i],
                inv_mass: im,
                inv_inertia: rot_inv(im, spine_dz[i], 2.2),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::Z,
                    min_twist: -0.34,
                    max_twist: 0.34,
                    max_swing_a: 0.48,
                    max_swing_b: 0.35,
                },
                capsule_radius: (0.118 + 0.005 * i as f32) * gs,
                local_tip: Vec3::new(0.0, 0.0, spine_dz[i]),
            };
        }

        bones[IslandBone::Neck as usize] = RigidBoneState {
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            parent_local_offset: Vec3::new(0.0, -0.015 * hs, 0.075 * hs),
            prior_local_rot: Quat::IDENTITY,
            prior_stiffness: 0.08,
            inv_mass: 1.0,
            inv_inertia: rot_inv(1.0, 0.09 * hs, 2.5),
            limit: JointLimit::SwingTwist {
                twist_axis: Vec3::Z,
                min_twist: -0.55,
                max_twist: 0.55,
                max_swing_a: 0.62,
                max_swing_b: 0.45,
            },
            capsule_radius: 0.055 * gs,
            local_tip: Vec3::new(0.0, 0.0, 0.065 * hs),
        };
        bones[IslandBone::Head as usize] = RigidBoneState {
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            parent_local_offset: Vec3::new(0.0, -0.012 * hs, 0.068 * hs),
            prior_local_rot: Quat::IDENTITY,
            prior_stiffness: 0.06,
            inv_mass: 1.1,
            inv_inertia: rot_inv(1.1, 0.12 * hs, 3.0),
            limit: JointLimit::SwingTwist {
                twist_axis: Vec3::Z,
                min_twist: -0.68,
                max_twist: 0.68,
                max_swing_a: 0.68,
                max_swing_b: 0.48,
            },
            capsule_radius: 0.090 * gs.clamp(0.88, 1.12),
            local_tip: Vec3::new(0.0, 0.0, 0.12 * hs),
        };

        for (sign, clav, upper, fore, hand) in [
            (
                1.0f32,
                IslandBone::LClavicle,
                IslandBone::LUpperArm,
                IslandBone::LForearm,
                IslandBone::LHand,
            ),
            (
                -1.0f32,
                IslandBone::RClavicle,
                IslandBone::RUpperArm,
                IslandBone::RForearm,
                IslandBone::RHand,
            ),
        ] {
            let clav_len = 0.166 * hs * ss;
            let upper_len = 0.2995 * hs;
            let fore_len = 0.2588 * hs;
            let hand_len = 0.075 * hs;
            let upper_rest_local = Quat::from_axis_angle(Vec3::Y, sign * 0.85);
            let fore_rest_local = Quat::from_axis_angle(Vec3::Z * (-sign), 0.35);

            bones[clav as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(sign * 0.024 * hs * ss, 0.005 * hs, 0.015 * hs),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: 0.14,
                inv_mass: 0.85,
                inv_inertia: rot_inv(0.85, clav_len, 2.0),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::X * sign,
                    min_twist: -0.25,
                    max_twist: 0.25,
                    max_swing_a: 0.45,
                    max_swing_b: 0.45,
                },
                capsule_radius: 0.050 * gs,
                local_tip: Vec3::new(sign * clav_len, 0.0, 0.0),
            };
            bones[upper as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(sign * clav_len, 0.0, 0.0),
                prior_local_rot: upper_rest_local,
                prior_stiffness: 0.015,
                inv_mass: 1.20,
                inv_inertia: rot_inv(1.20, upper_len, 4.5),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::X * sign,
                    min_twist: -1.45,
                    max_twist: 1.45,
                    max_swing_a: 2.15,
                    max_swing_b: 1.95,
                },
                capsule_radius: 0.042 * gs,
                local_tip: Vec3::new(sign * upper_len, 0.0, 0.0),
            };
            bones[fore as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(sign * upper_len, 0.0, 0.0),
                prior_local_rot: fore_rest_local,
                prior_stiffness: 0.01,
                inv_mass: 1.40,
                inv_inertia: rot_inv(1.40, fore_len, 5.0),
                limit: JointLimit::Hinge {
                    hinge_axis: Vec3::Z * (-sign),
                    min_angle: 0.03,
                    max_angle: 2.53,
                },
                capsule_radius: 0.036 * gs,
                local_tip: Vec3::new(sign * fore_len, 0.0, 0.0),
            };
            bones[hand as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(sign * fore_len, 0.0, 0.0),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: 0.008,
                inv_mass: 1.60,
                inv_inertia: rot_inv(1.60, hand_len, 4.0),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::X * sign,
                    min_twist: -85.0f32.to_radians(),
                    max_twist: 85.0f32.to_radians(),
                    max_swing_a: 68.0f32.to_radians(),
                    max_swing_b: 38.0f32.to_radians(),
                },
                capsule_radius: 0.032 * gs.clamp(0.85, 1.15),
                local_tip: Vec3::new(sign * hand_len, 0.0, 0.0),
            };
        }

        for (sign, thigh, calf, foot) in [
            (1.0f32, IslandBone::LThigh, IslandBone::LCalf, IslandBone::LFoot),
            (-1.0f32, IslandBone::RThigh, IslandBone::RCalf, IslandBone::RFoot),
        ] {
            let hip_x = sign * 0.095 * hs * hp;
            let upper_leg = 0.445 * hs;
            let lower_leg = 0.425 * hs;
            bones[thigh as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(hip_x, -0.008 * hs, -0.038 * hs),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: 0.04,
                inv_mass: 0.90,
                inv_inertia: rot_inv(0.90, upper_leg, 4.0),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::NEG_Z,
                    min_twist: -0.70,
                    max_twist: 0.70,
                    max_swing_a: 2.20,
                    max_swing_b: 1.30,
                },
                capsule_radius: 0.072 * gs,
                local_tip: Vec3::new(0.0, 0.0, -upper_leg),
            };
            bones[calf as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(0.0, 0.0, -upper_leg),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: 0.02,
                inv_mass: 1.10,
                inv_inertia: rot_inv(1.10, lower_leg, 4.5),
                limit: JointLimit::Hinge {
                    hinge_axis: Vec3::X,
                    min_angle: 0.0,
                    max_angle: 2.48,
                },
                capsule_radius: 0.052 * gs,
                local_tip: Vec3::new(0.0, 0.0, -lower_leg),
            };
            bones[foot as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(0.0, 0.0, -lower_leg),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: 0.02,
                inv_mass: 1.25,
                inv_inertia: rot_inv(1.25, 0.16 * hs, 3.5),
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::NEG_Y,
                    min_twist: -0.45,
                    max_twist: 0.45,
                    max_swing_a: 0.95,
                    max_swing_b: 0.45,
                },
                capsule_radius: 0.044 * gs.clamp(0.85, 1.15),
                local_tip: Vec3::new(0.0, -0.155 * hs, -0.052 * hs),
            };
        }

        let seg_len = if has_shaft {
            (build.shaft_length_m / 3.0).max(0.035)
        } else {
            0.05
        };
        let shaft_r = if has_shaft { build.shaft_radius_m } else { 0.018 };
        bones[IslandBone::ShaftBase as usize] = RigidBoneState {
            pos: Vec3::ZERO,
            rot: Quat::IDENTITY,
            parent_local_offset: Vec3::new(0.0, -0.105 * gs, -0.075 * hs),
            prior_local_rot: Quat::IDENTITY,
            prior_stiffness: 0.02,
            inv_mass: if has_shaft { 1.4 } else { 0.0 },
            inv_inertia: if has_shaft { rot_inv(1.4, seg_len, 4.0) } else { 0.0 },
            limit: JointLimit::SwingTwist {
                twist_axis: Vec3::NEG_Y,
                min_twist: -0.35,
                max_twist: 0.35,
                max_swing_a: 0.78,
                max_swing_b: 0.55,
            },
            capsule_radius: shaft_r,
            local_tip: Vec3::new(0.0, -seg_len, 0.0),
        };
        for (bone, stiff) in [(IslandBone::ShaftMid, 0.015), (IslandBone::ShaftTip, 0.01)] {
            bones[bone as usize] = RigidBoneState {
                pos: Vec3::ZERO,
                rot: Quat::IDENTITY,
                parent_local_offset: Vec3::new(0.0, -seg_len, 0.0),
                prior_local_rot: Quat::IDENTITY,
                prior_stiffness: stiff,
                inv_mass: if has_shaft { 1.6 } else { 0.0 },
                inv_inertia: if has_shaft { rot_inv(1.6, seg_len, 4.0) } else { 0.0 },
                limit: JointLimit::SwingTwist {
                    twist_axis: Vec3::NEG_Y,
                    min_twist: -0.25,
                    max_twist: 0.25,
                    max_swing_a: 0.45,
                    max_swing_b: 0.45,
                },
                capsule_radius: shaft_r,
                local_tip: Vec3::new(0.0, -seg_len, 0.0),
            };
        }

        let septum_sep_y = (0.062 * gs).max(0.054);
        let v_r_max = (0.020 * gs.clamp(0.88, 1.08)).min(0.021);
        let a_r_max = (0.018 * gs.clamp(0.88, 1.08)).min(0.019);
        let vaginal_corridor = LocalCorridorSpline {
            kind: CorridorKind::Vaginal,
            anchor_bone: IslandBone::Pelvis,
            p0: Vec3::new(0.0, -0.022 * gs, -0.118 * hs),
            p1: Vec3::new(0.0, 0.010 * gs, -0.075 * hs),
            p2: Vec3::new(0.0, 0.028 * gs, -0.022 * hs),
            p3: Vec3::new(0.0, 0.036 * gs, 0.028 * hs),
            rest_radius_m: 0.004,
            max_dilated_radius_m: v_r_max,
        };
        let anal_corridor = LocalCorridorSpline {
            kind: CorridorKind::Anal,
            anchor_bone: IslandBone::Pelvis,
            p0: vaginal_corridor.p0 + Vec3::new(0.0, septum_sep_y, 0.004),
            p1: vaginal_corridor.p1 + Vec3::new(0.0, septum_sep_y, 0.005),
            p2: vaginal_corridor.p2 + Vec3::new(0.0, septum_sep_y, 0.005),
            p3: vaginal_corridor.p3 + Vec3::new(0.0, septum_sep_y, 0.004),
            rest_radius_m: 0.003,
            max_dilated_radius_m: a_r_max,
        };
        let mouth_local_on_head = Vec3::new(0.001, -0.100 * gs.clamp(0.9, 1.12), -0.019 * hs);
        let oral_corridor = LocalCorridorSpline {
            kind: CorridorKind::Oral,
            anchor_bone: IslandBone::Head,
            p0: mouth_local_on_head,
            p1: mouth_local_on_head + Vec3::new(0.0, 0.042, 0.004),
            p2: mouth_local_on_head + Vec3::new(0.0, 0.082, -0.004),
            p3: mouth_local_on_head + Vec3::new(0.0, 0.118, -0.024),
            rest_radius_m: 0.006,
            max_dilated_radius_m: 0.022,
        };

        let mut actor = Self {
            build,
            root_pos,
            root_yaw_rad,
            has_shaft,
            bones,
            mouth_local_on_head,
            vaginal_corridor,
            anal_corridor,
            oral_corridor,
        };
        actor.reset_fk_from_priors();
        actor
    }

    pub fn reset_fk_from_priors(&mut self) {
        let root_rot = Quat::from_rotation_z(self.root_yaw_rad);
        let pel_idx = IslandBone::Pelvis as usize;
        let pel_local_pos = Vec3::new(0.0, 0.0, 0.960 * self.build.height_scale);
        self.bones[pel_idx].pos = self.root_pos + root_rot * pel_local_pos;
        self.bones[pel_idx].rot = (root_rot * self.bones[pel_idx].prior_local_rot).normalize();
        for bone in IslandBone::ALL.iter().skip(1) {
            let idx = *bone as usize;
            let p_idx = bone.parent().unwrap() as usize;
            let p_pos = self.bones[p_idx].pos;
            let p_rot = self.bones[p_idx].rot;
            self.bones[idx].pos = p_pos + p_rot * self.bones[idx].parent_local_offset;
            self.bones[idx].rot = (p_rot * self.bones[idx].prior_local_rot).normalize();
        }
    }

    #[inline]
    pub fn enforce_exact_hierarchy_fk(&mut self) {
        for bone in IslandBone::ALL.iter().skip(1) {
            let idx = *bone as usize;
            let p_idx = bone.parent().unwrap() as usize;
            let p_pos = self.bones[p_idx].pos;
            let p_rot = self.bones[p_idx].rot;
            self.bones[idx].pos = p_pos + p_rot * self.bones[idx].parent_local_offset;
        }
    }

    pub fn extract_cr_frame_local_rotations(&self) -> [Quat; ISLAND_BONE_COUNT] {
        let mut out = [Quat::IDENTITY; ISLAND_BONE_COUNT];
        let root_rot = Quat::from_rotation_z(self.root_yaw_rad);
        out[0] = (root_rot.conjugate() * self.bones[0].rot).normalize();
        for bone in IslandBone::ALL.iter().skip(1) {
            let idx = *bone as usize;
            let p_idx = bone.parent().unwrap() as usize;
            out[idx] = (self.bones[p_idx].rot.conjugate() * self.bones[idx].rot).normalize();
        }
        out
    }

    #[inline]
    pub fn world_point(&self, bone: IslandBone, local_offset: Vec3) -> Vec3 {
        let b = &self.bones[bone as usize];
        b.pos + b.rot * local_offset
    }

    pub fn min_dilated_septum_clearance_mm(&self) -> f32 {
        let mut min_clear = f32::MAX;
        for i in 0..=10 {
            let t = i as f32 / 10.0;
            let (pv, _) = self.vaginal_corridor.sample_local(t);
            let (pa, _) = self.anal_corridor.sample_local(t);
            let clear = (pa - pv).length()
                - self.vaginal_corridor.max_dilated_radius_m
                - self.anal_corridor.max_dilated_radius_m;
            min_clear = min_clear.min(clear);
        }
        min_clear * 1000.0
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ProceduralOrificeDrivers {
    pub oral_open: f32,
    pub vaginal_dilate: f32,
    pub anal_dilate: f32,
    pub contact_depth_mm: f32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct IslandSolveTelemetry {
    pub iterations: usize,
    pub max_pair_contact_err_mm: f32,
    pub max_world_pin_err_mm: f32,
    pub max_corridor_radial_err_mm: f32,
    pub max_obb_penetration_mm: f32,
    pub max_self_penetration_mm: f32,
    pub max_inter_actor_torso_pen_mm: f32,
    pub max_elbow_twist_deg: f32,
    pub wrist_clamp_count: u32,
    pub min_septum_clearance_mm: f32,
    pub drivers: ProceduralOrificeDrivers,
}

#[derive(Debug, Clone, Copy)]
pub struct IslandSolverConfig {
    pub iterations: usize,
    pub enable_terminal_polish: bool,
    pub enable_self_collision: bool,
    pub enable_inter_actor_collision: bool,
}

impl Default for IslandSolverConfig {
    fn default() -> Self {
        Self {
            iterations: 16,
            enable_terminal_polish: true,
            enable_self_collision: true,
            enable_inter_actor_collision: true,
        }
    }
}

#[inline]
pub fn swing_twist_decompose(q: Quat, axis: Vec3) -> (Quat, Quat, f32) {
    let qn = if q.w < 0.0 { -q } else { q }.normalize();
    let ax = axis.normalize_or_zero();
    let v = Vec3::new(qn.x, qn.y, qn.z);
    let proj = ax * v.dot(ax);
    let twist = Quat::from_xyzw(proj.x, proj.y, proj.z, qn.w).normalize();
    let swing = (qn * twist.conjugate()).normalize();
    let sin_half = Vec3::new(twist.x, twist.y, twist.z).dot(ax);
    let angle = 2.0 * sin_half.atan2(twist.w);
    (swing, twist, angle)
}

#[inline]
pub fn project_joint_limit(q_loc: Quat, limit: JointLimit) -> (Quat, bool) {
    match limit {
        JointLimit::Free => (q_loc.normalize(), false),
        JointLimit::Hinge {
            hinge_axis,
            min_angle,
            max_angle,
        } => {
            let ax = hinge_axis.normalize_or_zero();
            let (_, _, angle) = swing_twist_decompose(q_loc, ax);
            let clamped = angle.clamp(min_angle, max_angle);
            let out = Quat::from_axis_angle(ax, clamped).normalize();
            let did_clamp = (clamped - angle).abs() > 1e-3 || out.dot(q_loc).abs() < 0.9999;
            (out, did_clamp)
        }
        JointLimit::SwingTwist {
            twist_axis,
            min_twist,
            max_twist,
            max_swing_a,
            max_swing_b,
        } => {
            let ax = twist_axis.normalize_or_zero();
            let (swing, _, twist_ang) = swing_twist_decompose(q_loc, ax);
            let clamped_twist = twist_ang.clamp(min_twist, max_twist);
            let mut clamped = (clamped_twist - twist_ang).abs() > 1e-3;
            let (swing_axis, swing_ang) = swing.to_axis_angle();
            let max_swing = 0.5 * (max_swing_a + max_swing_b);
            let clamped_swing = if swing_ang > max_swing && swing_ang > 1e-5 {
                clamped = true;
                Quat::from_axis_angle(swing_axis, max_swing)
            } else {
                swing
            };
            let q_twist = Quat::from_axis_angle(ax, clamped_twist);
            ((clamped_swing * q_twist).normalize(), clamped)
        }
    }
}

/// Fast linearized small-angle quaternion update (zero `sin`/`cos`/`acos` in hot Gauss-Seidel loop!).
#[inline]
fn apply_small_rot_fast(q: &mut Quat, d_theta: Vec3) {
    let len2 = d_theta.length_squared();
    if len2 > 1e-12 {
        let w = if len2 > 0.36 {
            d_theta * (0.60 / len2.sqrt())
        } else {
            d_theta
        };
        let dq = Quat::from_xyzw(0.5 * w.x, 0.5 * w.y, 0.5 * w.z, 0.0) * *q;
        *q = Quat::from_xyzw(q.x + dq.x, q.y + dq.y, q.z + dq.z, q.w + dq.w).normalize();
    }
}

/// Fast linearized angular spring pulling `rot` toward `target` (zero `acos`/`sin`/`cos`!).
#[inline]
fn apply_xpbd_rot_toward_fast(rot: &mut Quat, target: Quat, inv_i: f32, compliance: f32) {
    if inv_i <= 0.0 {
        return;
    }
    let gain = (inv_i / (inv_i + compliance)).min(0.85);
    let t = if rot.dot(target) < 0.0 { -target } else { target };
    // NLERP is exact first-order XPBD angular projection with zero transcendentals
    *rot = Quat::from_xyzw(
        rot.x + (t.x - rot.x) * gain,
        rot.y + (t.y - rot.y) * gain,
        rot.z + (t.z - rot.z) * gain,
        rot.w + (t.w - rot.w) * gain,
    )
    .normalize();
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn apply_xpbd_pair_pos(
    pos_a: &mut Vec3,
    rot_a: &mut Quat,
    r_a: Vec3,
    inv_m_a: f32,
    inv_i_a: f32,
    pos_b: &mut Vec3,
    rot_b: &mut Quat,
    r_b: Vec3,
    inv_m_b: f32,
    inv_i_b: f32,
    delta_x: Vec3,
    compliance: f32,
) {
    let c2 = delta_x.length_squared();
    if c2 < 1e-12 {
        return;
    }
    let c = c2.sqrt();
    let n = delta_x / c;
    let rxa = r_a.cross(n);
    let rxb = r_b.cross(n);
    let w_a = inv_m_a + inv_i_a * rxa.length_squared();
    let w_b = inv_m_b + inv_i_b * rxb.length_squared();
    let denom = w_a + w_b + compliance;
    if denom < 1e-9 {
        return;
    }
    let p_imp = n * (c / denom);
    if inv_m_a > 0.0 {
        *pos_a += p_imp * inv_m_a;
    }
    if inv_i_a > 0.0 {
        apply_small_rot_fast(rot_a, r_a.cross(p_imp) * inv_i_a);
    }
    if inv_m_b > 0.0 {
        *pos_b -= p_imp * inv_m_b;
    }
    if inv_i_b > 0.0 {
        apply_small_rot_fast(rot_b, r_b.cross(-p_imp) * inv_i_b);
    }
}

#[inline]
fn closest_points_between_segments(a0: Vec3, a1: Vec3, b0: Vec3, b1: Vec3) -> (Vec3, Vec3) {
    let d1 = a1 - a0;
    let d2 = b1 - b0;
    let r = a0 - b0;
    let a = d1.dot(d1);
    let e = d2.dot(d2);
    let f = d2.dot(r);
    let (s, t) = if a <= 1e-8 && e <= 1e-8 {
        (0.0, 0.0)
    } else if a <= 1e-8 {
        (0.0, (f / e).clamp(0.0, 1.0))
    } else {
        let c = d1.dot(r);
        if e <= 1e-8 {
            ((-c / a).clamp(0.0, 1.0), 0.0)
        } else {
            let b = d1.dot(d2);
            let denom = a * e - b * b;
            let mut s = if denom != 0.0 {
                ((b * f - c * e) / denom).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let mut t = (b * s + f) / e;
            if t < 0.0 {
                t = 0.0;
                s = (-c / a).clamp(0.0, 1.0);
            } else if t > 1.0 {
                t = 1.0;
                s = ((b - c) / a).clamp(0.0, 1.0);
            }
            (s, t)
        }
    };
    (a0 + d1 * s, b0 + d2 * t)
}

#[inline]
fn solve_single_joint(actor: &mut IslandActor, pi: usize, ci: usize, project_limits: bool) {
    if actor.bones[ci].inv_mass <= 0.0 && actor.bones[ci].inv_inertia <= 0.0 {
        return;
    }
    let (mut pp, mut pr, pim, pii) = {
        let p = &actor.bones[pi];
        (p.pos, p.rot, p.inv_mass, p.inv_inertia)
    };
    let (mut cp, mut cr, cim, cii, p_off, lim) = {
        let c = &actor.bones[ci];
        (c.pos, c.rot, c.inv_mass, c.inv_inertia, c.parent_local_offset, c.limit)
    };
    let r_p = pr * p_off;
    let delta = cp - (pp + r_p);
    apply_xpbd_pair_pos(
        &mut pp, &mut pr, r_p, pim, pii, &mut cp, &mut cr, Vec3::ZERO, cim, cii, delta, 0.0,
    );
    if project_limits {
        let q_loc = (pr.conjugate() * cr).normalize();
        let (q_clamped, did_clamp) = project_joint_limit(q_loc, lim);
        if did_clamp {
            let target_cr = (pr * q_clamped).normalize();
            let w_sum = pii + cii;
            if w_sum > 1e-8 {
                let frac_c = cii / w_sum;
                let tc = if cr.dot(target_cr) < 0.0 { -target_cr } else { target_cr };
                let new_cr = Quat::from_xyzw(
                    cr.x + (tc.x - cr.x) * frac_c,
                    cr.y + (tc.y - cr.y) * frac_c,
                    cr.z + (tc.z - cr.z) * frac_c,
                    cr.w + (tc.w - cr.w) * frac_c,
                )
                .normalize();
                let delta_p = (new_cr * cr.conjugate()).conjugate();
                cr = new_cr;
                let frac_p = pii / w_sum;
                let tp = (delta_p * pr).normalize();
                let tp = if pr.dot(tp) < 0.0 { -tp } else { tp };
                pr = Quat::from_xyzw(
                    pr.x + (tp.x - pr.x) * frac_p,
                    pr.y + (tp.y - pr.y) * frac_p,
                    pr.z + (tp.z - pr.z) * frac_p,
                    pr.w + (tp.w - pr.w) * frac_p,
                )
                .normalize();
            }
        }
    }
    actor.bones[pi].pos = pp;
    actor.bones[pi].rot = pr;
    actor.bones[ci].pos = cp;
    actor.bones[ci].rot = cr;
}

/// Evaluate minimum clearance of an arm's elbow + forearm midpoint against world OBBs and own torso.
fn arm_clearance(
    actor: &IslandActor,
    elbow_pos: Vec3,
    wrist_pos: Vec3,
    r_fore: f32,
    obstacles: &[WorldObb],
    check_torso: bool,
) -> f32 {
    let mut min_clear = f32::MAX;
    let mid = elbow_pos.lerp(wrist_pos, 0.5);
    for obb in obstacles {
        for p in [elbow_pos, mid, wrist_pos] {
            let (sd, _) = obb.signed_distance_and_normal(p);
            min_clear = min_clear.min(sd - r_fore);
        }
    }
    if check_torso {
        const TORSO: [IslandBone; 4] = [
            IslandBone::Pelvis,
            IslandBone::Spine1,
            IslandBone::Spine2,
            IslandBone::Spine3,
        ];
        for &tb in &TORSO {
            let ti = tb as usize;
            let t0 = actor.bones[ti].pos;
            let t1 = t0 + actor.bones[ti].rot * actor.bones[ti].local_tip;
            let (pa, pt) = closest_points_between_segments(elbow_pos, wrist_pos, t0, t1);
            min_clear = min_clear.min((pa - pt).length() - (r_fore + actor.bones[ti].capsule_radius));
        }
    }
    min_clear
}

/// Exact 1-step analytical 2-bone arm polish (`UpperArm` + strict 1-DoF hinge `Forearm` + `Hand`)
/// with OBB + self-collision elbow-pole search and strict `0.0°` forearm axial twist!
fn polish_arm_2bone_exact(
    actor: &mut IslandActor,
    is_left: bool,
    local_hand_offset: Vec3,
    target_world: Vec3,
    align_axis_opt: Option<(Vec3, Vec3)>,
    obstacles: &[WorldObb],
    check_torso: bool,
) {
    let sign = if is_left { 1.0f32 } else { -1.0f32 };
    let (upper, fore, hand) = if is_left {
        (IslandBone::LUpperArm, IslandBone::LForearm, IslandBone::LHand)
    } else {
        (IslandBone::RUpperArm, IslandBone::RForearm, IslandBone::RHand)
    };

    let shoulder_pos = actor.bones[upper as usize].pos;
    let l1 = actor.bones[fore as usize].parent_local_offset.length();
    let l2 = actor.bones[hand as usize].parent_local_offset.length();
    let r_fore = actor.bones[fore as usize].capsule_radius;

    let mut desired_hand_rot = actor.bones[hand as usize].rot;
    if let Some((loc_ax, world_target_ax)) = align_axis_opt {
        let cur_ax = (desired_hand_rot * loc_ax).normalize_or_zero();
        let q_align = Quat::from_rotation_arc(cur_ax, world_target_ax.normalize_or_zero());
        desired_hand_rot = (q_align * desired_hand_rot).normalize();
    }

    let solve_for_hand_rot = |actor_ref: &IslandActor, h_rot: Quat| -> (Quat, Vec3, Quat, Vec3, Quat) {
        let wrist_target = target_world - h_rot * local_hand_offset;
        let to_wrist = wrist_target - shoulder_pos;
        let max_reach = (l1 + l2) * 0.9995;
        let min_reach = (l1 - l2).abs() + 0.04;
        let dist = to_wrist.length().clamp(min_reach, max_reach);
        let dir = to_wrist.try_normalize().unwrap_or(Vec3::NEG_Y);

        let cos_elbow = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
        let elbow_flex = (std::f32::consts::PI - cos_elbow.acos()).clamp(0.03, 2.53);
        let cos_shoulder = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
        let alpha = cos_shoulder.acos();

        let cur_elbow = actor_ref.bones[fore as usize].pos;
        let pole_raw = (cur_elbow - shoulder_pos) - dir * (cur_elbow - shoulder_pos).dot(dir);
        let mut best_pole = pole_raw.try_normalize().unwrap_or_else(|| {
            let fb = (actor_ref.bones[IslandBone::Spine3 as usize].rot
                * Vec3::new(sign * 0.65, 0.55, -0.50))
            .normalize_or_zero();
            (fb - dir * fb.dot(dir)).normalize_or_zero()
        });

        // If current elbow/forearm penetrates an OBB or own torso, sample swivel angles around `dir`
        // to find the closest collision-free elbow pole!
        if !obstacles.is_empty() || check_torso {
            let cand_elbow = |p_dir: Vec3| -> Vec3 {
                let u_d = (dir * alpha.cos() + p_dir * alpha.sin()).normalize();
                shoulder_pos + u_d * l1
            };
            let mut best_clear =
                arm_clearance(actor_ref, cand_elbow(best_pole), shoulder_pos + dir * dist, r_fore, obstacles, check_torso);
            if best_clear < 0.002 {
                // Sweep outward/upward swivel offsets around `dir`
                for deg in [
                    20.0f32, -20.0, 40.0, -40.0, 65.0, -65.0, 95.0, -95.0, 130.0, -130.0, 165.0,
                ] {
                    let p_try = (Quat::from_axis_angle(dir, deg.to_radians()) * best_pole).normalize();
                    let cl = arm_clearance(
                        actor_ref,
                        cand_elbow(p_try),
                        shoulder_pos + dir * dist,
                        r_fore,
                        obstacles,
                        check_torso,
                    );
                    if cl > best_clear {
                        best_clear = cl;
                        best_pole = p_try;
                        if cl >= 0.015 {
                            break;
                        }
                    }
                }
            }
        }

        let u_dir = (dir * alpha.cos() + best_pole * alpha.sin()).normalize();
        let f_dir = ((dir * dist - u_dir * l1) / l2).normalize_or_zero();
        let hinge_world = u_dir
            .cross(f_dir)
            .try_normalize()
            .unwrap_or_else(|| best_pole.cross(dir).normalize_or_zero());

        let col_x = u_dir * sign;
        let col_z = (hinge_world * (-sign)).normalize_or_zero();
        let col_y = col_z.cross(col_x).normalize_or_zero();
        let col_z = col_x.cross(col_y).normalize_or_zero();
        let u_rot = Quat::from_mat3(&Mat3::from_cols(col_x, col_y, col_z)).normalize();
        let e_pos = shoulder_pos + u_rot * actor_ref.bones[fore as usize].parent_local_offset;
        let f_rot = (u_rot * Quat::from_axis_angle(Vec3::Z * (-sign), elbow_flex)).normalize();
        let w_pos = e_pos + f_rot * actor_ref.bones[hand as usize].parent_local_offset;
        let (h_loc, _) =
            project_joint_limit(f_rot.conjugate() * h_rot, actor_ref.bones[hand as usize].limit);
        let h_final = (f_rot * h_loc).normalize();
        (u_rot, e_pos, f_rot, w_pos, h_final)
    };

    let (mut ur, mut ep, mut fr, mut wp, mut hr) = solve_for_hand_rot(actor, desired_hand_rot);
    if local_hand_offset.length_squared() > 1e-6 {
        // Fixed-point polish (up to 4 micro-steps) so wrist-limit clamping and `local_hand_offset`
        // converge simultaneously to `< 0.1 mm` with `0.0°` forearm twist!
        for _ in 0..4 {
            if (wp + hr * local_hand_offset - target_world).length() <= 0.0004 {
                break;
            }
            (ur, ep, fr, wp, hr) = solve_for_hand_rot(actor, hr);
        }
    }
    actor.bones[upper as usize].rot = ur;
    actor.bones[fore as usize].pos = ep;
    actor.bones[fore as usize].rot = fr;
    actor.bones[hand as usize].pos = wp;
    actor.bones[hand as usize].rot = hr;
}

fn polish_leg_2bone_exact(
    actor: &mut IslandActor,
    is_left: bool,
    local_foot_offset: Vec3,
    target_world: Vec3,
    world_foot_rot: Option<Quat>,
) {
    let (thigh, calf, foot) = if is_left {
        (IslandBone::LThigh, IslandBone::LCalf, IslandBone::LFoot)
    } else {
        (IslandBone::RThigh, IslandBone::RCalf, IslandBone::RFoot)
    };
    let hip_pos = actor.bones[thigh as usize].pos;
    let l1 = actor.bones[calf as usize].parent_local_offset.length();
    let l2 = actor.bones[foot as usize].parent_local_offset.length();

    let f_rot = world_foot_rot.unwrap_or(actor.bones[foot as usize].rot);
    let ankle_target = target_world - f_rot * local_foot_offset;
    let to_ankle = ankle_target - hip_pos;
    let max_reach = (l1 + l2) * 0.9995;
    let min_reach = (l1 - l2).abs() + 0.04;
    let dist = to_ankle.length().clamp(min_reach, max_reach);
    let dir = to_ankle.try_normalize().unwrap_or(Vec3::NEG_Z);

    let cos_knee = ((l1 * l1 + l2 * l2 - dist * dist) / (2.0 * l1 * l2)).clamp(-1.0, 1.0);
    let knee_flex = (std::f32::consts::PI - cos_knee.acos()).clamp(0.0, 2.48);
    let cos_hip = ((l1 * l1 + dist * dist - l2 * l2) / (2.0 * l1 * dist)).clamp(-1.0, 1.0);
    let alpha = cos_hip.acos();

    let cur_knee = actor.bones[calf as usize].pos;
    let pole_raw = (cur_knee - hip_pos) - dir * (cur_knee - hip_pos).dot(dir);
    let pole_dir = pole_raw.try_normalize().unwrap_or_else(|| {
        let fwd = (actor.bones[IslandBone::Pelvis as usize].rot * Vec3::NEG_Y).normalize_or_zero();
        (fwd - dir * fwd.dot(dir)).normalize_or_zero()
    });

    let u_dir = (dir * alpha.cos() + pole_dir * alpha.sin()).normalize();
    let f_dir = ((dir * dist - u_dir * l1) / l2).normalize_or_zero();
    let hinge_world = u_dir
        .cross(f_dir)
        .try_normalize()
        .unwrap_or_else(|| pole_dir.cross(dir).normalize_or_zero());
    let col_z = -u_dir;
    let col_x = hinge_world.normalize_or_zero();
    let col_y = col_z.cross(col_x).normalize_or_zero();
    let col_x = col_y.cross(col_z).normalize_or_zero();
    let thigh_rot = Quat::from_mat3(&Mat3::from_cols(col_x, col_y, col_z)).normalize();
    let knee_pos = hip_pos + thigh_rot * actor.bones[calf as usize].parent_local_offset;
    let calf_rot = (thigh_rot * Quat::from_axis_angle(Vec3::X, knee_flex)).normalize();
    let ankle_pos = knee_pos + calf_rot * actor.bones[foot as usize].parent_local_offset;

    actor.bones[thigh as usize].rot = thigh_rot;
    actor.bones[calf as usize].pos = knee_pos;
    actor.bones[calf as usize].rot = calf_rot;
    actor.bones[foot as usize].pos = ankle_pos;
    actor.bones[foot as usize].rot = f_rot;
}

/// Exact kneeling knee-pivot polish: snaps `Pelvis` onto the sphere of radius `upper_leg` above
/// pinned floor knees (`LCalf`, `RCalf`), aims `Thigh` directly to the pinned knee (`0.0 mm` lift!),
/// and keeps the shin resting flat on the floor along the pinned ankle target!
fn polish_kneeling_knee_pivot(
    actor: &mut IslandActor,
    l_knee_target: Vec3,
    r_knee_target: Vec3,
    l_ankle_target: Option<Vec3>,
    r_ankle_target: Option<Vec3>,
) {
    let l1 = actor.bones[IslandBone::LCalf as usize].parent_local_offset.length();
    let hip_l_off = actor.bones[IslandBone::LThigh as usize].parent_local_offset;
    let hip_r_off = actor.bones[IslandBone::RThigh as usize].parent_local_offset;
    let pel_rot = actor.bones[IslandBone::Pelvis as usize].rot;

    // Project pelvis position so both hip sockets sit at exact `upper_leg` distance from pinned knees!
    let knees_mid = l_knee_target.lerp(r_knee_target, 0.5);
    let hips_mid_off = pel_rot * hip_l_off.lerp(hip_r_off, 0.5);
    let cur_hip_mid = actor.bones[IslandBone::Pelvis as usize].pos + hips_mid_off;
    let to_hip = cur_hip_mid - knees_mid;
    // Account for slight lateral hip-to-knee spread
    let half_hip_w = (pel_rot * (hip_l_off - hip_r_off)).length() * 0.5;
    let half_knee_w = (l_knee_target - r_knee_target).length() * 0.5;
    let lat_d = (half_hip_w - half_knee_w).abs();
    let eff_r = (l1 * l1 - lat_d * lat_d).max(0.04).sqrt();
    let dir = to_hip.try_normalize().unwrap_or(Vec3::Z);
    actor.bones[IslandBone::Pelvis as usize].pos = knees_mid + dir * eff_r - hips_mid_off;
    actor.enforce_exact_hierarchy_fk();

    for (thigh, calf, foot, knee_tgt, ankle_tgt) in [
        (IslandBone::LThigh, IslandBone::LCalf, IslandBone::LFoot, l_knee_target, l_ankle_target),
        (IslandBone::RThigh, IslandBone::RCalf, IslandBone::RFoot, r_knee_target, r_ankle_target),
    ] {
        let hip_p = actor.bones[thigh as usize].pos;
        let u_dir = (knee_tgt - hip_p).try_normalize().unwrap_or(Vec3::NEG_Z);
        let s_dir = ankle_tgt
            .and_then(|a| (a - knee_tgt).try_normalize())
            .unwrap_or_else(|| (actor.bones[IslandBone::Pelvis as usize].rot * Vec3::Y).normalize_or_zero());
        let hinge_w = u_dir
            .cross(s_dir)
            .try_normalize()
            .unwrap_or_else(|| (actor.bones[IslandBone::Pelvis as usize].rot * Vec3::X).normalize_or_zero());
        let col_z = -u_dir;
        let col_x = hinge_w;
        let col_y = col_z.cross(col_x).normalize_or_zero();
        let col_x = col_y.cross(col_z).normalize_or_zero();
        let t_rot = Quat::from_mat3(&Mat3::from_cols(col_x, col_y, col_z)).normalize();
        let k_pos = hip_p + t_rot * actor.bones[calf as usize].parent_local_offset;
        let knee_flex = u_dir.angle_between(s_dir).clamp(0.0, 2.48);
        let c_rot = (t_rot * Quat::from_axis_angle(Vec3::X, knee_flex)).normalize();
        let f_pos = k_pos + c_rot * actor.bones[foot as usize].parent_local_offset;
        actor.bones[thigh as usize].rot = t_rot;
        actor.bones[calf as usize].pos = k_pos;
        actor.bones[calf as usize].rot = c_rot;
        actor.bones[foot as usize].pos = f_pos;
    }
}

/// Exact 3-segment shaft polish aligning `ShaftBase -> ShaftMid -> ShaftTip` smoothly along `corridor`.
fn polish_corridor_shaft_exact(
    actors: &mut [IslandActor],
    actor_driver: usize,
    actor_receiver: usize,
    corridor: LocalCorridorSpline,
    depth_frac: f32,
) {
    if actor_driver == actor_receiver || !actors[actor_driver].has_shaft {
        return;
    }
    let canal_len = corridor.arc_length_approx();
    let seg_len = actors[actor_driver].bones[IslandBone::ShaftBase as usize]
        .local_tip
        .length()
        .max(0.03);
    let tip_depth_m = (depth_frac.clamp(0.15, 0.98) * canal_len).min(seg_len * 3.0);

    let (p_tip_loc, _) = corridor.sample_local((tip_depth_m / canal_len).clamp(0.0, 1.0));
    let target_tip_w = actors[actor_receiver].world_point(corridor.anchor_bone, p_tip_loc);
    let (p_mid_loc, _) =
        corridor.sample_local(((tip_depth_m - seg_len).max(0.0) / canal_len).clamp(0.0, 1.0));
    let target_mid_w = actors[actor_receiver].world_point(corridor.anchor_bone, p_mid_loc);

    let p0 = actors[actor_driver].bones[IslandBone::ShaftBase as usize].pos;
    let mut j1 = p0 + (target_mid_w - p0).normalize_or_zero() * seg_len;
    let mut j2 = j1 + (target_tip_w - j1).normalize_or_zero() * seg_len;
    let mut j3 = target_tip_w;
    for k in 0..8 {
        j3 = target_tip_w;
        j2 = j3 + (j2 - j3).normalize_or_zero() * seg_len;
        if k < 4 {
            j2 = j2.lerp(target_mid_w, 0.25);
        }
        j1 = j2 + (j1 - j2).normalize_or_zero() * seg_len;
        j1 = p0 + (j1 - p0).normalize_or_zero() * seg_len;
        j2 = j1 + (j2 - j1).normalize_or_zero() * seg_len;
        j3 = j2 + (j3 - j2).normalize_or_zero() * seg_len;
    }

    let aim_neg_y = |from: Vec3, to: Vec3, prev_rot: Quat| -> Quat {
        let dir = (to - from).try_normalize().unwrap_or(Vec3::NEG_Y);
        let cur = (prev_rot * Vec3::NEG_Y).normalize_or_zero();
        (Quat::from_rotation_arc(cur, dir) * prev_rot).normalize()
    };
    let pel_rot = actors[actor_driver].bones[IslandBone::Pelvis as usize].rot;
    let r0 = aim_neg_y(p0, j1, pel_rot);
    let r1 = aim_neg_y(j1, j2, r0);
    let r2 = aim_neg_y(j2, j3, r1);
    actors[actor_driver].bones[IslandBone::ShaftBase as usize].pos = p0;
    actors[actor_driver].bones[IslandBone::ShaftBase as usize].rot = r0;
    actors[actor_driver].bones[IslandBone::ShaftMid as usize].pos = j1;
    actors[actor_driver].bones[IslandBone::ShaftMid as usize].rot = r1;
    actors[actor_driver].bones[IslandBone::ShaftTip as usize].pos = j2;
    actors[actor_driver].bones[IslandBone::ShaftTip as usize].rot = r2;
}

/// Solve an entire N-actor Interaction Island in one unified Gauss-Seidel XPBD / PBIK pass
/// plus optional 1-step exact terminal polish. Zero heap allocations.
pub fn solve_island(
    actors: &mut [IslandActor],
    constraints: &[IslandConstraint],
    obstacles: &[WorldObb],
    cfg: &IslandSolverConfig,
) -> IslandSolveTelemetry {
    let mut tel = IslandSolveTelemetry {
        iterations: cfg.iterations,
        min_septum_clearance_mm: f32::MAX,
        ..Default::default()
    };

    for actor in actors.iter() {
        tel.min_septum_clearance_mm = tel
            .min_septum_clearance_mm
            .min(actor.min_dilated_septum_clearance_mm());
    }

    // Main coupled Symmetric Gauss-Seidel XPBD loop with LRA reach coupling
    for iter in 0..cfg.iterations {
        let do_limits = iter % 3 == 2 || iter >= cfg.iterations - 2;
        let do_collisions = iter % 3 == 0 || iter >= cfg.iterations - 2;
        let prior_scale = if iter < cfg.iterations - 4 { 1.0 } else { 0.30 };

        // 1. Soft base-pose restoring prior (linearized NLERP — zero trig!)
        for actor in actors.iter_mut() {
            let root_rot = Quat::from_rotation_z(actor.root_yaw_rad);
            let pel_target = (root_rot * actor.bones[0].prior_local_rot).normalize();
            apply_xpbd_rot_toward_fast(
                &mut actor.bones[0].rot,
                pel_target,
                actor.bones[0].inv_inertia,
                1.0 / (actor.bones[0].prior_stiffness * prior_scale).max(1e-4),
            );
            for bone in IslandBone::ALL.iter().skip(1) {
                let idx = *bone as usize;
                if actor.bones[idx].inv_inertia <= 0.0 {
                    continue;
                }
                let p_idx = bone.parent().unwrap() as usize;
                let target_rot =
                    (actor.bones[p_idx].rot * actor.bones[idx].prior_local_rot).normalize();
                apply_xpbd_rot_toward_fast(
                    &mut actor.bones[idx].rot,
                    target_rot,
                    actor.bones[idx].inv_inertia,
                    1.0 / (actor.bones[idx].prior_stiffness * prior_scale).max(1e-4),
                );
            }
        }

        // 2. Active scene constraints + Long-Range Attachment (LRA) reach coupling
        for c in constraints {
            match *c {
                IslandConstraint::WorldPin {
                    actor: a_idx,
                    bone,
                    local_offset,
                    world_target,
                    compliance,
                    world_rot,
                    rot_compliance,
                    ..
                } => {
                    let b = &mut actors[a_idx].bones[bone as usize];
                    let r_w = b.rot * local_offset;
                    let delta = world_target - (b.pos + r_w);
                    let mut dp = world_target;
                    let mut dr = Quat::IDENTITY;
                    apply_xpbd_pair_pos(
                        &mut b.pos, &mut b.rot, r_w, b.inv_mass, b.inv_inertia, &mut dp, &mut dr,
                        Vec3::ZERO, 0.0, 0.0, delta, compliance,
                    );
                    if let Some(wr) = world_rot {
                        apply_xpbd_rot_toward_fast(&mut b.rot, wr, b.inv_inertia, rot_compliance);
                    }
                    // LRA: keep pelvis within leg length of pinned knees/feet so torso never floats!
                    if matches!(bone, IslandBone::LCalf | IslandBone::RCalf) && local_offset == Vec3::ZERO {
                        let hip_b = if bone == IslandBone::LCalf {
                            IslandBone::LThigh
                        } else {
                            IslandBone::RThigh
                        };
                        let max_l = actors[a_idx].bones[bone as usize].parent_local_offset.length() * 0.995;
                        let hip_off = actors[a_idx].bones[hip_b as usize].parent_local_offset;
                        let pel = &mut actors[a_idx].bones[IslandBone::Pelvis as usize];
                        let rw = pel.rot * hip_off;
                        let diff = (pel.pos + rw) - world_target;
                        let d = diff.length();
                        if d > max_l && d > 1e-5 {
                            let corr = diff * ((max_l - d) / d);
                            let mut dp2 = world_target;
                            let mut dr2 = Quat::IDENTITY;
                            apply_xpbd_pair_pos(
                                &mut pel.pos, &mut pel.rot, rw, pel.inv_mass, pel.inv_inertia,
                                &mut dp2, &mut dr2, Vec3::ZERO, 0.0, 0.0, corr, 0.0,
                            );
                        }
                    }
                }
                IslandConstraint::PairContact {
                    actor_a,
                    bone_a,
                    local_a,
                    actor_b,
                    bone_b,
                    local_b,
                    target_distance,
                    compliance,
                    align_axes,
                    ..
                } => {
                    let (ia, ib) = (bone_a as usize, bone_b as usize);
                    if actor_a == actor_b && ia == ib {
                        continue;
                    }
                    let (mut pa, mut ra, ba_im, ba_ii) = {
                        let ba = &actors[actor_a].bones[ia];
                        (ba.pos, ba.rot, ba.inv_mass, ba.inv_inertia)
                    };
                    let (mut pb, mut rb, bb_im, bb_ii) = {
                        let bb = &actors[actor_b].bones[ib];
                        (bb.pos, bb.rot, bb.inv_mass, bb.inv_inertia)
                    };
                    let rw_a = ra * local_a;
                    let rw_b = rb * local_b;
                    let diff = (pb + rw_b) - (pa + rw_a);
                    let dist = diff.length();
                    let delta = if target_distance > 1e-5 && dist > 1e-5 {
                        diff * ((dist - target_distance) / dist)
                    } else {
                        diff
                    };
                    apply_xpbd_pair_pos(
                        &mut pa, &mut ra, rw_a, ba_im, ba_ii, &mut pb, &mut rb, rw_b, bb_im, bb_ii,
                        delta, compliance,
                    );
                    if let Some((ax_a, ax_b, r_comp)) = align_axes {
                        let target_ax = (rb * ax_b).normalize_or_zero();
                        let cur_ax = (ra * ax_a).normalize_or_zero();
                        let q_al = Quat::from_rotation_arc(cur_ax, target_ax);
                        let target_ra = (q_al * ra).normalize();
                        apply_xpbd_rot_toward_fast(&mut ra, target_ra, ba_ii, r_comp);
                    }
                    actors[actor_a].bones[ia].pos = pa;
                    actors[actor_a].bones[ia].rot = ra;
                    actors[actor_b].bones[ib].pos = pb;
                    actors[actor_b].bones[ib].rot = rb;

                    // Long-Range Attachment (LRA): if a hand contact exceeds arm reach from shoulder,
                    // directly couple Actor A's upper torso (`Spine3` + `Pelvis` hip/knee bend) and
                    // Actor B's target bone (`Head`/`Spine3`/`Pelvis`) using the ACTUAL wrist target!
                    if matches!(bone_a, IslandBone::LHand | IslandBone::RHand) {
                        let (upper_b, fore_b) = if bone_a == IslandBone::LHand {
                            (IslandBone::LUpperArm, IslandBone::LForearm)
                        } else {
                            (IslandBone::RUpperArm, IslandBone::RForearm)
                        };
                        let max_arm = (actors[actor_a].bones[fore_b as usize].parent_local_offset.length()
                            + actors[actor_a].bones[bone_a as usize].parent_local_offset.length())
                            * 0.92;
                        let sh_pos = actors[actor_a].bones[upper_b as usize].pos;
                        let tgt_pos = actors[actor_b].world_point(bone_b, local_b);
                        let wrist_tgt = tgt_pos - actors[actor_a].bones[ia].rot * local_a;
                        let span = wrist_tgt - sh_pos;
                        let span_len = span.length();
                        if span_len > max_arm && span_len > 1e-5 {
                            let excess = span_len - max_arm;
                            let pull = span * (excess / span_len);
                            let s3_i = IslandBone::Spine3 as usize;
                            let (mut ps, mut rs, sim, sii) = {
                                let b = &actors[actor_a].bones[s3_i];
                                (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                            };
                            let (mut pt, mut rt, tim, tii) = {
                                let b = &actors[actor_b].bones[ib];
                                (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                            };
                            let rw_s = sh_pos - ps;
                            let rw_t = rt * local_b;
                            apply_xpbd_pair_pos(
                                &mut ps, &mut rs, rw_s, sim, sii, &mut pt, &mut rt, rw_t, tim, tii,
                                pull, 0.0,
                            );
                            actors[actor_a].bones[s3_i].pos = ps;
                            actors[actor_a].bones[s3_i].rot = rs;
                            actors[actor_b].bones[ib].pos = pt;
                            actors[actor_b].bones[ib].rot = rt;

                            // Break vertical-column buckling singularity: distribute gentle forward lean
                            // into both actors' spines + allow standing taller partner's pelvis to dip/lean!
                            let bend_step = (excess * 0.95).min(0.18);
                            for sp in [IslandBone::Spine0, IslandBone::Spine1, IslandBone::Spine2] {
                                let si = sp as usize;
                                let ax_a = actors[actor_a].bones[si].rot * Vec3::X;
                                apply_small_rot_fast(&mut actors[actor_a].bones[si].rot, ax_a * bend_step);
                                if actor_b != actor_a {
                                    let ax_b = actors[actor_b].bones[si].rot * Vec3::X;
                                    apply_small_rot_fast(&mut actors[actor_b].bones[si].rot, ax_b * bend_step);
                                }
                            }
                            if actor_b != actor_a && pull.z > 0.015 {
                                let pel_b = &mut actors[actor_b].bones[IslandBone::Pelvis as usize];
                                if pel_b.inv_mass > 0.0 {
                                    pel_b.pos.z -= (pull.z * 0.35).min(0.045);
                                }
                            } else if actor_b != actor_a && pull.z < -0.015 {
                                let pel_a = &mut actors[actor_a].bones[IslandBone::Pelvis as usize];
                                if pel_a.inv_mass > 0.0 {
                                    pel_a.pos.z += (pull.z * 0.35).max(-0.045);
                                    let fwd_a = pel_a.rot * Vec3::NEG_Y;
                                    pel_a.pos += fwd_a * (excess * 0.25).min(0.03);
                                }
                            }
                        }
                    }
                }
                IslandConstraint::CorridorTrack {
                    actor_driver,
                    actor_receiver,
                    corridor,
                    depth_frac,
                    compliance,
                } => {
                    if actor_driver == actor_receiver || !actors[actor_driver].has_shaft {
                        continue;
                    }
                    let recv_b = corridor.anchor_bone as usize;
                    let canal_len = corridor.arc_length_approx();
                    let shaft_len = actors[actor_driver].build.shaft_length_m.max(0.09);
                    let tip_depth_m = (depth_frac.clamp(0.15, 0.98) * canal_len).min(shaft_len);

                    // LRA: directly couple Driver's `Pelvis` (at `ShaftBase` offset) with Receiver's
                    // corridor target so extreme height differences align pelvis/head in 2–3 iterations!
                    let (p_tip_loc, _) = corridor.sample_local((tip_depth_m / canal_len).clamp(0.0, 1.0));
                    let sb_off = actors[actor_driver].bones[IslandBone::ShaftBase as usize].parent_local_offset;
                    {
                        let pel_i = IslandBone::Pelvis as usize;
                        let (mut pd, mut rd, dim, dii) = {
                            let b = &actors[actor_driver].bones[pel_i];
                            (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                        };
                        let (mut pr, mut rr, rim, rii) = {
                            let b = &actors[actor_receiver].bones[recv_b];
                            (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                        };
                        let rw_d = rd * sb_off;
                        let rw_r = rr * p_tip_loc;
                        let span = (pr + rw_r) - (pd + rw_d);
                        let span_len = span.length();
                        let max_d = shaft_len * 0.85;
                        let min_d = shaft_len * 0.45;
                        if span_len > max_d && span_len > 1e-5 {
                            let pull = span * ((span_len - max_d) / span_len);
                            apply_xpbd_pair_pos(
                                &mut pd, &mut rd, rw_d, dim, dii, &mut pr, &mut rr, rw_r, rim, rii,
                                pull, 0.0,
                            );
                            if corridor.anchor_bone == IslandBone::Pelvis && pull.z.abs() > 0.015 {
                                if pull.z > 0.0 {
                                    pr.z -= (pull.z * 0.45).min(0.04);
                                    pr.y += (pull.z * 0.30).min(0.03);
                                } else {
                                    pd.z += (pull.z * 0.45).max(-0.04);
                                    pd.y -= (pull.z * 0.30).max(-0.03);
                                }
                            }
                            actors[actor_driver].bones[pel_i].pos = pd;
                            actors[actor_driver].bones[pel_i].rot = rd;
                            actors[actor_receiver].bones[recv_b].pos = pr;
                            actors[actor_receiver].bones[recv_b].rot = rr;
                        } else if span_len < min_d && span_len > 1e-5 {
                            // Keep pelvises from telescoping closer than minimum shaft bend radius
                            let push = span * ((span_len - min_d) / span_len);
                            apply_xpbd_pair_pos(
                                &mut pd, &mut rd, rw_d, dim, dii, &mut pr, &mut rr, rw_r, rim, rii,
                                push, 0.0,
                            );
                            actors[actor_driver].bones[pel_i].pos = pd;
                            actors[actor_driver].bones[pel_i].rot = rd;
                            actors[actor_receiver].bones[recv_b].pos = pr;
                            actors[actor_receiver].bones[recv_b].rot = rr;
                        }
                    }

                    // 3-point curved corridor spline tracking on ShaftTip / ShaftMid / ShaftBase
                    let samples = [
                        (
                            IslandBone::ShaftTip,
                            actors[actor_driver].bones[IslandBone::ShaftTip as usize].local_tip,
                            tip_depth_m,
                        ),
                        (
                            IslandBone::ShaftMid,
                            Vec3::ZERO,
                            (tip_depth_m - shaft_len * 0.333).max(0.0),
                        ),
                        (
                            IslandBone::ShaftBase,
                            Vec3::ZERO,
                            (tip_depth_m - shaft_len * 0.666).max(-0.04),
                        ),
                    ];
                    for (s_bone, s_loc, s_m) in samples {
                        let (loc_p, loc_t) = if s_m >= 0.0 {
                            corridor.sample_local((s_m / canal_len).clamp(0.0, 1.0))
                        } else {
                            let (p0, t0) = corridor.sample_local(0.0);
                            (p0 + t0 * s_m, t0)
                        };
                        let si = s_bone as usize;
                        let (mut pd, mut rd, dim, dii) = {
                            let b = &actors[actor_driver].bones[si];
                            (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                        };
                        let (mut pr, mut rr, rim, rii) = {
                            let b = &actors[actor_receiver].bones[recv_b];
                            (b.pos, b.rot, b.inv_mass, b.inv_inertia)
                        };
                        let rw_d = rd * s_loc;
                        let rw_r = rr * loc_p;
                        let delta = (pr + rw_r) - (pd + rw_d);
                        apply_xpbd_pair_pos(
                            &mut pd, &mut rd, rw_d, dim, dii, &mut pr, &mut rr, rw_r, rim, rii,
                            delta, compliance,
                        );
                        let cur_fwd = (rd * Vec3::NEG_Y).normalize_or_zero();
                        let tgt_fwd = (rr * loc_t).normalize_or_zero();
                        let q_al = Quat::from_rotation_arc(cur_fwd, tgt_fwd);
                        let target_rd = (q_al * rd).normalize();
                        apply_xpbd_rot_toward_fast(&mut rd, target_rd, dii, compliance + 0.02);

                        actors[actor_driver].bones[si].pos = pd;
                        actors[actor_driver].bones[si].rot = rd;
                        actors[actor_receiver].bones[recv_b].pos = pr;
                        actors[actor_receiver].bones[recv_b].rot = rr;
                    }
                }
                IslandConstraint::FloorSupport {
                    actor: a_idx,
                    bone,
                    local_offset,
                    floor_z,
                    radius,
                } => {
                    let b = &mut actors[a_idx].bones[bone as usize];
                    let r_w = b.rot * local_offset;
                    let p = b.pos + r_w;
                    let pen = (floor_z + radius) - p.z;
                    if pen > 0.0 {
                        let mut dp = p;
                        let mut dr = Quat::IDENTITY;
                        apply_xpbd_pair_pos(
                            &mut b.pos, &mut b.rot, r_w, b.inv_mass, b.inv_inertia, &mut dp,
                            &mut dr, Vec3::ZERO, 0.0, 0.0, Vec3::new(0.0, 0.0, pen), 0.0,
                        );
                    }
                }
            }
        }

        // 3. World obstacle OBB SDF push-out
        if !obstacles.is_empty() && do_collisions {
            for actor in actors.iter_mut() {
                for bone in IslandBone::ALL {
                    let idx = bone as usize;
                    if actor.bones[idx].inv_mass <= 0.0 {
                        continue;
                    }
                    let r = actor.bones[idx].capsule_radius;
                    let tip = actor.bones[idx].local_tip;
                    for frac in [0.0f32, 0.5, 1.0] {
                        let rw = actor.bones[idx].rot * (tip * frac);
                        let wp = actor.bones[idx].pos + rw;
                        for obb in obstacles {
                            let (sd, n) = obb.signed_distance_and_normal(wp);
                            let pen = r - sd;
                            if pen > 0.0 {
                                let mut dp = wp;
                                let mut dr = Quat::IDENTITY;
                                let b = &mut actor.bones[idx];
                                apply_xpbd_pair_pos(
                                    &mut b.pos, &mut b.rot, rw, b.inv_mass, b.inv_inertia, &mut dp,
                                    &mut dr, Vec3::ZERO, 0.0, 0.0, n * pen, 0.0,
                                );
                            }
                        }
                    }
                }
            }
        }

        // 4. Arm-vs-Torso self-collision SDF push-out
        if cfg.enable_self_collision && do_collisions {
            const TORSO: [IslandBone; 4] = [
                IslandBone::Pelvis,
                IslandBone::Spine1,
                IslandBone::Spine2,
                IslandBone::Spine3,
            ];
            const ARMS: [IslandBone; 4] = [
                IslandBone::LForearm,
                IslandBone::LHand,
                IslandBone::RForearm,
                IslandBone::RHand,
            ];
            for actor in actors.iter_mut() {
                for &ab in &ARMS {
                    let ai = ab as usize;
                    let a0 = actor.bones[ai].pos;
                    let a1 = a0 + actor.bones[ai].rot * actor.bones[ai].local_tip;
                    let ra_cap = actor.bones[ai].capsule_radius;
                    for &tb in &TORSO {
                        let ti = tb as usize;
                        let t0 = actor.bones[ti].pos;
                        let t1 = t0 + actor.bones[ti].rot * actor.bones[ti].local_tip;
                        let rt_cap = actor.bones[ti].capsule_radius;
                        let (pa, pt) = closest_points_between_segments(a0, a1, t0, t1);
                        let diff = pa - pt;
                        let dist = diff.length();
                        let min_d = ra_cap + rt_cap;
                        if dist < min_d {
                            let n = if dist > 1e-5 { diff / dist } else { Vec3::NEG_Y };
                            let pen = min_d - dist;
                            let rw = pa - actor.bones[ai].pos;
                            let mut dp = pt;
                            let mut dr = Quat::IDENTITY;
                            let b = &mut actor.bones[ai];
                            apply_xpbd_pair_pos(
                                &mut b.pos, &mut b.rot, rw, b.inv_mass, b.inv_inertia, &mut dp,
                                &mut dr, Vec3::ZERO, 0.0, 0.0, n * pen, 0.0,
                            );
                        }
                    }
                }
            }
        }

        // 5. Inter-actor torso-vs-torso anti-clipping
        if cfg.enable_inter_actor_collision && actors.len() >= 2 && do_collisions {
            const CORE: [IslandBone; 3] = [IslandBone::Spine1, IslandBone::Spine2, IslandBone::Spine3];
            for i in 0..actors.len() {
                for j in (i + 1)..actors.len() {
                    for &ba in &CORE {
                        for &bb in &CORE {
                            let ia = ba as usize;
                            let ib = bb as usize;
                            let (mut pa, mut ra, ima, iia, cap_a, tip_a) = {
                                let b = &actors[i].bones[ia];
                                (b.pos, b.rot, b.inv_mass, b.inv_inertia, b.capsule_radius, b.local_tip)
                            };
                            let (mut pb, mut rb, imb, iib, cap_b, tip_b) = {
                                let b = &actors[j].bones[ib];
                                (b.pos, b.rot, b.inv_mass, b.inv_inertia, b.capsule_radius, b.local_tip)
                            };
                            let (ca, cb) = closest_points_between_segments(
                                pa,
                                pa + ra * tip_a,
                                pb,
                                pb + rb * tip_b,
                            );
                            let diff = ca - cb;
                            let dist = diff.length();
                            let min_d = cap_a + cap_b;
                            if dist < min_d {
                                let n = if dist > 1e-5 { diff / dist } else { Vec3::Y };
                                let pen = min_d - dist;
                                let r_ca = ca - pa;
                                let r_cb = cb - pb;
                                apply_xpbd_pair_pos(
                                    &mut pa, &mut ra, r_ca, ima, iia, &mut pb, &mut rb, r_cb, imb,
                                    iib, n * pen, 0.0,
                                );
                                actors[i].bones[ia].pos = pa;
                                actors[i].bones[ia].rot = ra;
                                actors[j].bones[ib].pos = pb;
                                actors[j].bones[ib].rot = rb;
                            }
                        }
                    }
                }
            }
        }

        // 6. Symmetric Gauss-Seidel articulated joints
        for actor in actors.iter_mut() {
            for bone in IslandBone::ALL.iter().skip(1).rev() {
                solve_single_joint(actor, bone.parent().unwrap() as usize, *bone as usize, false);
            }
            for bone in IslandBone::ALL.iter().skip(1) {
                solve_single_joint(actor, bone.parent().unwrap() as usize, *bone as usize, do_limits);
            }
        }
    }

    // Hard-project every joint limit once cleanly & enforce exact rigid FK
    for actor in actors.iter_mut() {
        for bone in IslandBone::ALL.iter().skip(1) {
            let ci = *bone as usize;
            let pi = bone.parent().unwrap() as usize;
            let pr = actor.bones[pi].rot;
            let q_loc = (pr.conjugate() * actor.bones[ci].rot).normalize();
            let (q_clamped, _) = project_joint_limit(q_loc, actor.bones[ci].limit);
            actor.bones[ci].rot = (pr * q_clamped).normalize();
        }
        actor.enforce_exact_hierarchy_fk();
    }

    // 1-step exact terminal polish (Locked Decision #5):
    // 1) Exact seated pelvis / kneeling knee-pivot grounding,
    // 2) Exact 3-segment curved corridor shafts,
    // 3) Exact standing leg/hand WorldPins,
    // 4) Exact OBB/self-aware 2-bone arm polish on PairContacts.
    if cfg.enable_terminal_polish {
        // 1) Exact seated pelvis pins & kneeling knee-pivots
        let mut l_knees: [Option<Vec3>; 8] = [None; 8];
        let mut r_knees: [Option<Vec3>; 8] = [None; 8];
        let mut l_ankles: [Option<Vec3>; 8] = [None; 8];
        let mut r_ankles: [Option<Vec3>; 8] = [None; 8];
        for c in constraints {
            if let IslandConstraint::WorldPin {
                actor,
                bone,
                local_offset,
                world_target,
                ..
            } = *c
            {
                if actor < 8 {
                    match bone {
                        IslandBone::Pelvis if local_offset == Vec3::ZERO => {
                            actors[actor].bones[IslandBone::Pelvis as usize].pos = world_target;
                            actors[actor].enforce_exact_hierarchy_fk();
                        }
                        IslandBone::LCalf if local_offset == Vec3::ZERO => {
                            l_knees[actor] = Some(world_target);
                        }
                        IslandBone::RCalf if local_offset == Vec3::ZERO => {
                            r_knees[actor] = Some(world_target);
                        }
                        IslandBone::LCalf => l_ankles[actor] = Some(world_target),
                        IslandBone::RCalf => r_ankles[actor] = Some(world_target),
                        _ => {}
                    }
                }
            }
        }
        for a_idx in 0..actors.len().min(8) {
            if let (Some(lk), Some(rk)) = (l_knees[a_idx], r_knees[a_idx]) {
                polish_kneeling_knee_pivot(
                    &mut actors[a_idx],
                    lk,
                    rk,
                    l_ankles[a_idx],
                    r_ankles[a_idx],
                );
            }
        }

        // 2) Exact 3-segment curved corridor shaft polish + spine/head micro-reach for Oral corridors
        for c in constraints {
            if let IslandConstraint::CorridorTrack {
                actor_driver,
                actor_receiver,
                corridor,
                depth_frac,
                ..
            } = *c
            {
                let canal_len = corridor.arc_length_approx();
                let seg_len = actors[actor_driver].bones[IslandBone::ShaftBase as usize]
                    .local_tip
                    .length()
                    .max(0.03);
                let tip_depth_m = (depth_frac.clamp(0.15, 0.98) * canal_len).min(seg_len * 3.0);
                let (p_tip_loc, _) = corridor.sample_local((tip_depth_m / canal_len).clamp(0.0, 1.0));
                if corridor.kind == CorridorKind::Oral {
                    // Up to 5 micro-steps coupling driver's kneeling pelvis (on fixed knee sphere!)
                    // and receiver's spine/neck cleanly into oral shaft reach
                    let max_r = seg_len * 2.85;
                    for _ in 0..5 {
                        let p0 = actors[actor_driver].bones[IslandBone::ShaftBase as usize].pos;
                        let tgt = actors[actor_receiver].world_point(corridor.anchor_bone, p_tip_loc);
                        let span = tgt - p0;
                        let d = span.length();
                        if d <= max_r || d <= 1e-5 {
                            break;
                        }
                        let shift = span * ((d - max_r * 0.94) / d);
                        if actor_driver < 8 {
                            if let (Some(lk), Some(rk)) = (l_knees[actor_driver], r_knees[actor_driver]) {
                                actors[actor_driver].bones[IslandBone::Pelvis as usize].pos += shift * 0.65;
                                polish_kneeling_knee_pivot(
                                    &mut actors[actor_driver],
                                    lk,
                                    rk,
                                    l_ankles[actor_driver],
                                    r_ankles[actor_driver],
                                );
                            }
                        }
                        let p0_new = actors[actor_driver].bones[IslandBone::ShaftBase as usize].pos;
                        let tgt_new = actors[actor_receiver].world_point(corridor.anchor_bone, p_tip_loc);
                        let d2 = (tgt_new - p0_new).length();
                        if d2 > max_r && d2 > 1e-5 {
                            let delta = (p0_new - tgt_new) * ((d2 - max_r * 0.94) / d2);
                            for sp in [IslandBone::Spine0, IslandBone::Spine1, IslandBone::Spine2, IslandBone::Spine3, IslandBone::Neck] {
                                let si = sp as usize;
                                let pivot = actors[actor_receiver].bones[si].pos;
                                let cur_tgt = actors[actor_receiver].world_point(corridor.anchor_bone, p_tip_loc);
                                let r_cur = (cur_tgt - pivot).normalize_or_zero();
                                let r_des = (cur_tgt + delta * 0.40 - pivot).normalize_or_zero();
                                let q_d = Quat::from_rotation_arc(r_cur, r_des);
                                actors[actor_receiver].bones[si].rot =
                                    (q_d * actors[actor_receiver].bones[si].rot).normalize();
                                actors[actor_receiver].enforce_exact_hierarchy_fk();
                            }
                        }
                    }
                } else if corridor.anchor_bone == IslandBone::Pelvis {
                    let max_r = seg_len * 2.88;
                    let min_r = seg_len * 0.90;
                    for _ in 0..12 {
                        let p0 = actors[actor_driver].bones[IslandBone::ShaftBase as usize].pos;
                        let tgt = actors[actor_receiver].world_point(IslandBone::Pelvis, p_tip_loc);
                        let span = tgt - p0;
                        let d = span.length();
                        if (min_r..=max_r).contains(&d) || d <= 1e-5 {
                            break;
                        }
                        let desired_d = if d > max_r { max_r * 0.90 } else { min_r * 1.05 };
                        let shift = span * ((d - desired_d) / d);
                        actors[actor_driver].bones[IslandBone::Pelvis as usize].pos += shift * 0.80;
                        actors[actor_receiver].bones[IslandBone::Pelvis as usize].pos -= shift * 0.55;
                        for a_idx in [actor_driver, actor_receiver] {
                            if a_idx < 8 {
                                if let (Some(lk), Some(rk)) = (l_knees[a_idx], r_knees[a_idx]) {
                                    polish_kneeling_knee_pivot(
                                        &mut actors[a_idx],
                                        lk,
                                        rk,
                                        l_ankles[a_idx],
                                        r_ankles[a_idx],
                                    );
                                }
                            }
                        }
                    }
                }
                polish_corridor_shaft_exact(
                    actors,
                    actor_driver,
                    actor_receiver,
                    corridor,
                    depth_frac,
                );
            }
        }

        // 3) Exact standing feet & world-pinned hands
        // First, if any standing foot pin slightly exceeds straight-leg length (e.g. pelvis lifted
        // 3-5 mm during torso lean), lower Pelvis.z by the exact excess so standing feet hit 0.0 mm!
        for (a_idx, actor_ref) in actors.iter_mut().enumerate() {
            let mut max_leg_excess = 0.0f32;
            for c in constraints {
                if let IslandConstraint::WorldPin {
                    actor,
                    bone,
                    local_offset,
                    world_target,
                    world_rot,
                    exact_limb_polish: true,
                    ..
                } = *c
                {
                    if actor == a_idx && matches!(bone, IslandBone::LFoot | IslandBone::RFoot) {
                        let (thigh, calf) = if bone == IslandBone::LFoot {
                            (IslandBone::LThigh, IslandBone::LCalf)
                        } else {
                            (IslandBone::RThigh, IslandBone::RCalf)
                        };
                        let hip = actor_ref.bones[thigh as usize].pos;
                        let f_rot = world_rot.unwrap_or(actor_ref.bones[bone as usize].rot);
                        let ankle_t = world_target - f_rot * local_offset;
                        let max_l = (actor_ref.bones[calf as usize].parent_local_offset.length()
                            + actor_ref.bones[bone as usize].parent_local_offset.length())
                            * 0.998;
                        let d = (ankle_t - hip).length();
                        if d > max_l {
                            max_leg_excess = max_leg_excess.max(d - max_l);
                        }
                    }
                }
            }
            if max_leg_excess > 1e-4 && actor_ref.bones[IslandBone::Pelvis as usize].inv_mass > 0.0 {
                actor_ref.bones[IslandBone::Pelvis as usize].pos.z -= max_leg_excess + 0.001;
                actor_ref.enforce_exact_hierarchy_fk();
            }
        }
        for c in constraints {
            if let IslandConstraint::WorldPin {
                actor,
                bone,
                local_offset,
                world_target,
                world_rot,
                exact_limb_polish: true,
                ..
            } = *c
            {
                match bone {
                    IslandBone::LFoot | IslandBone::RFoot => polish_leg_2bone_exact(
                        &mut actors[actor],
                        bone == IslandBone::LFoot,
                        local_offset,
                        world_target,
                        world_rot,
                    ),
                    IslandBone::LHand | IslandBone::RHand => polish_arm_2bone_exact(
                        &mut actors[actor],
                        bone == IslandBone::LHand,
                        local_offset,
                        world_target,
                        None,
                        obstacles,
                        cfg.enable_self_collision,
                    ),
                    _ => {}
                }
            }
        }

        // 4a) Spine/clavicle micro-reach pass for ALL PairContacts BEFORE polishing individual arms
        //     (so adjusting spine for RHand can NEVER displace an already-polished LHand!).
        for c in constraints {
            if let IslandConstraint::PairContact {
                actor_a,
                bone_a,
                local_a,
                actor_b,
                bone_b,
                local_b,
                target_distance,
                exact_arm_polish: true,
                ..
            } = *c
            {
                if matches!(bone_a, IslandBone::LHand | IslandBone::RHand) {
                    let is_left = bone_a == IslandBone::LHand;
                    let (clav, upper, fore) = if is_left {
                        (IslandBone::LClavicle, IslandBone::LUpperArm, IslandBone::LForearm)
                    } else {
                        (IslandBone::RClavicle, IslandBone::RUpperArm, IslandBone::RForearm)
                    };
                    let l_max = (actors[actor_a].bones[fore as usize].parent_local_offset.length()
                        + actors[actor_a].bones[bone_a as usize].parent_local_offset.length())
                        * 0.975;
                    let target_b = actors[actor_b].world_point(bone_b, local_b);
                    let cur_a = actors[actor_a].world_point(bone_a, local_a);
                    let dir_ab = (cur_a - target_b).try_normalize().unwrap_or(Vec3::NEG_Y);
                    let target_w = target_b + dir_ab * target_distance;

                    for _ in 0..4 {
                        let sh = actors[actor_a].bones[upper as usize].pos;
                        let wt = target_w - actors[actor_a].bones[bone_a as usize].rot * local_a;
                        let d = (wt - sh).length();
                        if d <= l_max || d <= 1e-5 {
                            break;
                        }
                        let excess_vec = (wt - sh) * ((d - l_max * 0.95) / d);
                        for sp in [IslandBone::Spine0, IslandBone::Spine1, IslandBone::Spine2, IslandBone::Spine3, clav] {
                            let si = sp as usize;
                            let pi = sp.parent().unwrap() as usize;
                            let pivot = actors[actor_a].bones[si].pos;
                            let cur_sh = actors[actor_a].bones[upper as usize].pos;
                            let r_cur = (cur_sh - pivot).try_normalize().unwrap_or(Vec3::Z);
                            let r_des = (cur_sh + excess_vec * 0.45 - pivot).try_normalize().unwrap_or(r_cur);
                            let q_step = Quat::from_rotation_arc(r_cur, r_des);
                            let cand_rot = (q_step * actors[actor_a].bones[si].rot).normalize();
                            let pr = actors[actor_a].bones[pi].rot;
                            let (q_loc, _) = project_joint_limit(
                                pr.conjugate() * cand_rot,
                                actors[actor_a].bones[si].limit,
                            );
                            let prev_rot = actors[actor_a].bones[si].rot;
                            actors[actor_a].bones[si].rot = (pr * q_loc).normalize();
                            actors[actor_a].enforce_exact_hierarchy_fk();
                            let mut hit_obb = false;
                            for obb in obstacles {
                                let wp = actors[actor_a].bones[upper as usize].pos;
                                let (sd, _) = obb.signed_distance_and_normal(wp);
                                if sd < actors[actor_a].bones[upper as usize].capsule_radius {
                                    hit_obb = true;
                                    break;
                                }
                            }
                            if hit_obb {
                                actors[actor_a].bones[si].rot = prev_rot;
                                actors[actor_a].enforce_exact_hierarchy_fk();
                            }
                        }
                    }
                }
            }
        }

        // 4b) Independent per-arm exact OBB/torso-aware 2-bone polish (touches ONLY UpperArm/Forearm/Hand!)
        for c in constraints {
            if let IslandConstraint::PairContact {
                actor_a,
                bone_a,
                local_a,
                actor_b,
                bone_b,
                local_b,
                target_distance,
                align_axes,
                exact_arm_polish: true,
                ..
            } = *c
            {
                if matches!(bone_a, IslandBone::LHand | IslandBone::RHand) {
                    let target_b = actors[actor_b].world_point(bone_b, local_b);
                    let cur_a = actors[actor_a].world_point(bone_a, local_a);
                    let dir = (cur_a - target_b).try_normalize().unwrap_or(Vec3::NEG_Y);
                    let target_w = target_b + dir * target_distance;
                    let align_opt = align_axes.map(|(ax_a, ax_b, _)| {
                        (
                            ax_a,
                            (actors[actor_b].bones[bone_b as usize].rot * ax_b).normalize_or_zero(),
                        )
                    });
                    polish_arm_2bone_exact(
                        &mut actors[actor_a],
                        bone_a == IslandBone::LHand,
                        local_a,
                        target_w,
                        align_opt,
                        obstacles,
                        cfg.enable_self_collision,
                    );
                }
            }
        }
    }

    // Measure final verification telemetry (including final wrist-limit compliance!)
    for actor in actors.iter() {
        for (sign, fore, hand) in [
            (1.0f32, IslandBone::LForearm, IslandBone::LHand),
            (-1.0f32, IslandBone::RForearm, IslandBone::RHand),
        ] {
            let fi = fore as usize;
            let pi = fore.parent().unwrap() as usize;
            let q_loc = (actor.bones[pi].rot.conjugate() * actor.bones[fi].rot).normalize();
            let (_, _, twist_rad) = swing_twist_decompose(q_loc, Vec3::X * sign);
            tel.max_elbow_twist_deg = tel.max_elbow_twist_deg.max(twist_rad.abs().to_degrees());

            let hi = hand as usize;
            let q_h = (actor.bones[fi].rot.conjugate() * actor.bones[hi].rot).normalize();
            let (_, clamped) = project_joint_limit(q_h, actor.bones[hi].limit);
            if clamped {
                tel.wrist_clamp_count += 1;
            }
        }
    }

    for c in constraints {
        match *c {
            IslandConstraint::WorldPin {
                actor,
                bone,
                local_offset,
                world_target,
                ..
            } => {
                let err_mm =
                    (actors[actor].world_point(bone, local_offset) - world_target).length() * 1000.0;
                tel.max_world_pin_err_mm = tel.max_world_pin_err_mm.max(err_mm);
            }
            IslandConstraint::PairContact {
                actor_a,
                bone_a,
                local_a,
                actor_b,
                bone_b,
                local_b,
                target_distance,
                ..
            } => {
                let pa = actors[actor_a].world_point(bone_a, local_a);
                let pb = actors[actor_b].world_point(bone_b, local_b);
                let err_mm = ((pa - pb).length() - target_distance).abs() * 1000.0;
                tel.max_pair_contact_err_mm = tel.max_pair_contact_err_mm.max(err_mm);
            }
            IslandConstraint::CorridorTrack {
                actor_driver,
                actor_receiver,
                corridor,
                depth_frac,
                ..
            } => {
                let canal_len = corridor.arc_length_approx();
                let tip_pos = actors[actor_driver].world_point(
                    IslandBone::ShaftTip,
                    actors[actor_driver].bones[IslandBone::ShaftTip as usize].local_tip,
                );
                let (loc_p, _) = corridor.sample_local(depth_frac.clamp(0.15, 0.98));
                let tgt_pos = actors[actor_receiver].world_point(corridor.anchor_bone, loc_p);
                let err_mm = (tip_pos - tgt_pos).length() * 1000.0;
                tel.max_corridor_radial_err_mm = tel.max_corridor_radial_err_mm.max(err_mm);

                let depth_mm = (depth_frac * canal_len * 1000.0).max(0.0);
                let dilate = (actors[actor_driver].build.shaft_radius_m
                    / corridor.max_dilated_radius_m.max(0.005))
                .clamp(0.0, 1.0)
                    * (depth_mm / 35.0).clamp(0.0, 1.0);
                tel.drivers.contact_depth_mm = tel.drivers.contact_depth_mm.max(depth_mm);
                match corridor.kind {
                    CorridorKind::Oral => tel.drivers.oral_open = tel.drivers.oral_open.max(dilate),
                    CorridorKind::Vaginal => {
                        tel.drivers.vaginal_dilate = tel.drivers.vaginal_dilate.max(dilate)
                    }
                    CorridorKind::Anal => {
                        tel.drivers.anal_dilate = tel.drivers.anal_dilate.max(dilate)
                    }
                }
            }
            IslandConstraint::FloorSupport { .. } => {}
        }
    }

    for actor in actors.iter() {
        for bone in IslandBone::ALL {
            let idx = bone as usize;
            if actor.bones[idx].inv_mass <= 0.0 {
                continue;
            }
            let r = actor.bones[idx].capsule_radius;
            let tip = actor.bones[idx].local_tip;
            for frac in [0.0f32, 0.5, 1.0] {
                let wp = actor.world_point(bone, tip * frac);
                for obb in obstacles {
                    let (sd, _) = obb.signed_distance_and_normal(wp);
                    let pen_mm = (r - sd).max(0.0) * 1000.0;
                    tel.max_obb_penetration_mm = tel.max_obb_penetration_mm.max(pen_mm);
                }
            }
        }
    }

    const TORSO: [IslandBone; 4] = [
        IslandBone::Pelvis,
        IslandBone::Spine1,
        IslandBone::Spine2,
        IslandBone::Spine3,
    ];
    const ARMS: [IslandBone; 4] = [
        IslandBone::LForearm,
        IslandBone::LHand,
        IslandBone::RForearm,
        IslandBone::RHand,
    ];
    for actor in actors.iter() {
        for &ab in &ARMS {
            let ai = ab as usize;
            let a0 = actor.bones[ai].pos;
            let a1 = a0 + actor.bones[ai].rot * actor.bones[ai].local_tip;
            for &tb in &TORSO {
                let ti = tb as usize;
                let t0 = actor.bones[ti].pos;
                let t1 = t0 + actor.bones[ti].rot * actor.bones[ti].local_tip;
                let (pa, pt) = closest_points_between_segments(a0, a1, t0, t1);
                let pen_mm = (actor.bones[ai].capsule_radius + actor.bones[ti].capsule_radius
                    - (pa - pt).length())
                .max(0.0)
                    * 1000.0;
                tel.max_self_penetration_mm = tel.max_self_penetration_mm.max(pen_mm);
            }
        }
    }

    const CORE: [IslandBone; 3] = [IslandBone::Spine1, IslandBone::Spine2, IslandBone::Spine3];
    for i in 0..actors.len() {
        for j in (i + 1)..actors.len() {
            for &ba in &CORE {
                for &bb in &CORE {
                    let ia = ba as usize;
                    let ib = bb as usize;
                    let (ca, cb) = closest_points_between_segments(
                        actors[i].bones[ia].pos,
                        actors[i].world_point(ba, actors[i].bones[ia].local_tip),
                        actors[j].bones[ib].pos,
                        actors[j].world_point(bb, actors[j].bones[ib].local_tip),
                    );
                    let pen_mm = (actors[i].bones[ia].capsule_radius
                        + actors[j].bones[ib].capsule_radius
                        - (ca - cb).length())
                    .max(0.0)
                        * 1000.0;
                    tel.max_inter_actor_torso_pen_mm =
                        tel.max_inter_actor_torso_pen_mm.max(pen_mm);
                }
            }
        }
    }

    tel
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn add_standing_foot_pins(
        constraints: &mut Vec<IslandConstraint>,
        actor_idx: usize,
        actor: &IslandActor,
        floor_z: f32,
    ) {
        let foot_sole = Vec3::new(
            0.0,
            -0.06 * actor.build.height_scale,
            -0.052 * actor.build.height_scale,
        );
        for fb in [IslandBone::LFoot, IslandBone::RFoot] {
            let mut wp = actor.world_point(fb, foot_sole);
            wp.z = floor_z;
            constraints.push(IslandConstraint::WorldPin {
                actor: actor_idx,
                bone: fb,
                local_offset: foot_sole,
                world_target: wp,
                compliance: 0.0,
                world_rot: Some(Quat::from_rotation_z(actor.root_yaw_rad)),
                rot_compliance: 0.02,
                exact_limb_polish: true,
            });
        }
    }

    fn setup_kneeling_actor(
        actor: &mut IslandActor,
        actor_idx: usize,
        floor_z: f32,
        torso_lean_forward_rad: f32,
        constraints: &mut Vec<IslandConstraint>,
    ) {
        let hs = actor.build.height_scale;
        actor.bones[IslandBone::Pelvis as usize].prior_local_rot =
            Quat::from_rotation_x(torso_lean_forward_rad);
        for (thigh, calf, foot) in [
            (IslandBone::LThigh, IslandBone::LCalf, IslandBone::LFoot),
            (IslandBone::RThigh, IslandBone::RCalf, IslandBone::RFoot),
        ] {
            actor.bones[thigh as usize].prior_local_rot =
                Quat::from_rotation_x(-torso_lean_forward_rad);
            actor.bones[calf as usize].prior_local_rot = Quat::from_rotation_x(1.55);
            actor.bones[foot as usize].prior_local_rot = Quat::from_rotation_x(0.45);
        }
        actor.reset_fk_from_priors();
        let l_knee_z = actor.bones[IslandBone::LCalf as usize].pos.z;
        let dz = (floor_z + actor.bones[IslandBone::LCalf as usize].capsule_radius) - l_knee_z;
        for b in &mut actor.bones {
            b.pos.z += dz;
        }
        for cb in [IslandBone::LCalf, IslandBone::RCalf] {
            let mut knee_w = actor.bones[cb as usize].pos;
            knee_w.z = floor_z + actor.bones[cb as usize].capsule_radius;
            constraints.push(IslandConstraint::WorldPin {
                actor: actor_idx,
                bone: cb,
                local_offset: Vec3::ZERO,
                world_target: knee_w,
                compliance: 0.0,
                world_rot: None,
                rot_compliance: 0.0,
                exact_limb_polish: false,
            });
            let mut ankle_w = actor.world_point(cb, actor.bones[cb as usize].local_tip);
            ankle_w.z = floor_z + 0.045 * hs;
            constraints.push(IslandConstraint::WorldPin {
                actor: actor_idx,
                bone: cb,
                local_offset: actor.bones[cb as usize].local_tip,
                world_target: ankle_w,
                compliance: 0.001,
                world_rot: None,
                rot_compliance: 0.0,
                exact_limb_polish: false,
            });
        }
    }

    #[test]
    fn spike03_archetype1_tonic_care_prop_to_mouth_all_25_build_pairs() {
        let cfg = IslandSolverConfig::default();
        let mut worst_tip_err_mm = 0.0f32;
        let mut worst_elbow_twist_deg = 0.0f32;
        let mut worst_foot_lift_mm = 0.0f32;
        let mut worst_self_pen_mm = 0.0f32;
        let mut total_wrist_clamps = 0u32;
        let mut total_us = 0.0f64;
        let mut runs = 0usize;

        for giver_build in BodyBuildSpec::MATRIX_5 {
            for recv_build in BodyBuildSpec::MATRIX_5 {
                let pair_sep = 0.36 * (giver_build.girth_scale + recv_build.girth_scale) * 0.5
                    + 0.14 * (giver_build.height_scale + recv_build.height_scale) * 0.5;
                let giver = IslandActor::from_build(
                    giver_build,
                    Vec3::new(0.0, pair_sep * 0.5, 0.0),
                    0.0,
                    false,
                );
                let recv = IslandActor::from_build(
                    recv_build,
                    Vec3::new(0.0, -pair_sep * 0.5, 0.0),
                    std::f32::consts::PI,
                    false,
                );
                let mut actors = [giver, recv];

                let bottle_tip_local = Vec3::new(-0.075 * giver_build.height_scale, -0.04, 0.12);
                let mut constraints = Vec::new();
                add_standing_foot_pins(&mut constraints, 0, &actors[0], 0.0);
                add_standing_foot_pins(&mut constraints, 1, &actors[1], 0.0);
                constraints.push(IslandConstraint::PairContact {
                    actor_a: 0,
                    bone_a: IslandBone::RHand,
                    local_a: bottle_tip_local,
                    actor_b: 1,
                    bone_b: IslandBone::Head,
                    local_b: actors[1].mouth_local_on_head,
                    target_distance: 0.0,
                    compliance: 0.0,
                    align_axes: Some((Vec3::Z, Vec3::Y, 0.02)),
                    exact_arm_polish: true,
                });

                let t0 = Instant::now();
                let tel = solve_island(&mut actors, &constraints, &[], &cfg);
                total_us += t0.elapsed().as_secs_f64() * 1e6;
                runs += 1;

                if tel.max_pair_contact_err_mm > 3.0 {
                    let sh = actors[0].bones[IslandBone::RUpperArm as usize].pos;
                    let hd = actors[1].world_point(IslandBone::Head, actors[1].mouth_local_on_head);
                    let r_max = actors[0].bones[IslandBone::RForearm as usize].parent_local_offset.length()
                        + actors[0].bones[IslandBone::RHand as usize].parent_local_offset.length();
                    let w_pos = actors[0].bones[IslandBone::RHand as usize].pos;
                    let tip_p = actors[0].world_point(IslandBone::RHand, bottle_tip_local);
                    eprintln!("  [Arch1 MISS] {} -> {}: err={:.2}mm sh->hd={:.3}m sh->wt={:.3}m max_arm={:.3}m hand_off={:.3}m tip->hd={:.3}m",
                        giver_build.name, recv_build.name, tel.max_pair_contact_err_mm,
                        (hd - sh).length(), (hd - actors[0].bones[IslandBone::RHand as usize].rot * bottle_tip_local - sh).length(),
                        r_max, bottle_tip_local.length(), (tip_p - hd).length());
                    let _ = w_pos;
                }
                worst_tip_err_mm = worst_tip_err_mm.max(tel.max_pair_contact_err_mm);
                worst_elbow_twist_deg = worst_elbow_twist_deg.max(tel.max_elbow_twist_deg);
                worst_foot_lift_mm = worst_foot_lift_mm.max(tel.max_world_pin_err_mm);
                worst_self_pen_mm = worst_self_pen_mm.max(tel.max_self_penetration_mm);
                total_wrist_clamps += tel.wrist_clamp_count;

                let locals = actors[0].extract_cr_frame_local_rotations();
                assert!(locals.iter().all(|q| q.is_normalized()));
            }
        }

        let avg_us = total_us / runs as f64;
        eprintln!(
            "[Spike 0.3 Archetype 1 — 25 build pairs] avg={avg_us:.1} us | worst_tip={worst_tip_err_mm:.2} mm | worst_elbow_twist={worst_elbow_twist_deg:.3} deg | worst_foot={worst_foot_lift_mm:.2} mm | self_pen={worst_self_pen_mm:.2} mm | wrist_clamps={total_wrist_clamps}"
        );
        assert!(worst_tip_err_mm < 3.0, "tip err {worst_tip_err_mm} mm >= 3.0 mm");
        assert!(worst_elbow_twist_deg < 0.2, "elbow twist {worst_elbow_twist_deg} deg");
        assert!(worst_foot_lift_mm < 2.5, "foot pin err {worst_foot_lift_mm} mm");
        assert!(worst_self_pen_mm < 3.0, "self pen {worst_self_pen_mm} mm");
    }

    #[test]
    fn spike03_archetype2_asymmetric_seated_table_obstacle_scene() {
        let cfg = IslandSolverConfig::default();
        // Realistic tavern/camp 4-leg table: tabletop slab at z in [0.72, 0.76], corner legs at x=+-0.50, y=+-0.24
        let tabletop = WorldObb {
            center: Vec3::new(0.0, 0.0, 0.74),
            rotation: Quat::IDENTITY,
            half_extents: Vec3::new(0.55, 0.28, 0.02),
        };
        let table_legs = [
            WorldObb { center: Vec3::new(0.50, 0.24, 0.36), rotation: Quat::IDENTITY, half_extents: Vec3::new(0.04, 0.04, 0.36) },
            WorldObb { center: Vec3::new(-0.50, 0.24, 0.36), rotation: Quat::IDENTITY, half_extents: Vec3::new(0.04, 0.04, 0.36) },
            WorldObb { center: Vec3::new(0.50, -0.24, 0.36), rotation: Quat::IDENTITY, half_extents: Vec3::new(0.04, 0.04, 0.36) },
            WorldObb { center: Vec3::new(-0.50, -0.24, 0.36), rotation: Quat::IDENTITY, half_extents: Vec3::new(0.04, 0.04, 0.36) },
        ];
        let obstacles = [tabletop, table_legs[0], table_legs[1], table_legs[2], table_legs[3]];
        let seat_height_z = 0.45f32;

        let extreme_pairs = [
            (BodyBuildSpec::SKINNY_5_0, BodyBuildSpec::HEAVY_6_5),
            (BodyBuildSpec::HEAVY_6_5, BodyBuildSpec::SKINNY_5_0),
            (BodyBuildSpec::ARTHUR_5_11, BodyBuildSpec::AVG_FEMALE_5_5),
            (BodyBuildSpec::AVG_FEMALE_5_5, BodyBuildSpec::TALL_ATHLETIC_6_2),
        ];

        let mut worst_hand_err_mm = 0.0f32;
        let mut worst_obb_pen_mm = 0.0f32;
        let mut worst_pin_err_mm = 0.0f32;
        let mut worst_elbow_twist_deg = 0.0f32;
        let mut total_us = 0.0f64;

        for (init_build, seated_build) in extreme_pairs {
            let init_y = tabletop.half_extents.y + 0.14 * init_build.girth_scale + 0.04;
            let mut initiator =
                IslandActor::from_build(init_build, Vec3::new(0.0, init_y, 0.0), 0.0, false);
            initiator.bones[IslandBone::Spine0 as usize].prior_local_rot = Quat::from_rotation_x(0.22);
            initiator.bones[IslandBone::Spine1 as usize].prior_local_rot = Quat::from_rotation_x(0.22);
            initiator.bones[IslandBone::Spine2 as usize].prior_local_rot = Quat::from_rotation_x(0.18);
            initiator.reset_fk_from_priors();

            let seat_y = -(tabletop.half_extents.y + 0.15 * seated_build.girth_scale + 0.06);
            let mut seated = IslandActor::from_build(
                seated_build,
                Vec3::new(0.0, seat_y, 0.0),
                std::f32::consts::PI,
                false,
            );
            for (thigh, calf) in [
                (IslandBone::LThigh, IslandBone::LCalf),
                (IslandBone::RThigh, IslandBone::RCalf),
            ] {
                seated.bones[thigh as usize].prior_local_rot = Quat::from_rotation_x(-1.50);
                seated.bones[calf as usize].prior_local_rot = Quat::from_rotation_x(1.45);
            }
            seated.bones[IslandBone::Spine1 as usize].prior_local_rot = Quat::from_rotation_x(0.16);
            seated.bones[IslandBone::Spine2 as usize].prior_local_rot = Quat::from_rotation_x(0.16);
            seated.reset_fk_from_priors();
            let seat_pelvis_z = seat_height_z + 0.095 * seated_build.girth_scale;
            let dz = seat_pelvis_z - seated.bones[IslandBone::Pelvis as usize].pos.z;
            for b in &mut seated.bones {
                b.pos.z += dz;
            }

            let mut actors = [initiator, seated];
            let mut constraints = Vec::new();
            add_standing_foot_pins(&mut constraints, 0, &actors[0], 0.0);
            actors[1].bones[IslandBone::Pelvis as usize].inv_mass = 0.0;
            let seat_pel_w = actors[1].bones[IslandBone::Pelvis as usize].pos;
            constraints.push(IslandConstraint::WorldPin {
                actor: 1,
                bone: IslandBone::Pelvis,
                local_offset: Vec3::ZERO,
                world_target: seat_pel_w,
                compliance: 0.0,
                world_rot: Some(Quat::from_rotation_z(std::f32::consts::PI)),
                rot_compliance: 0.02,
                exact_limb_polish: false,
            });
            add_standing_foot_pins(&mut constraints, 1, &actors[1], 0.0);

            let cheek_local = Vec3::new(-0.065 * seated_build.girth_scale, -0.065, -0.02);
            constraints.push(IslandConstraint::PairContact {
                actor_a: 0,
                bone_a: IslandBone::RHand,
                local_a: Vec3::new(-0.075 * init_build.height_scale, 0.0, 0.0),
                actor_b: 1,
                bone_b: IslandBone::Head,
                local_b: cheek_local,
                target_distance: 0.0,
                compliance: 0.0,
                align_axes: None,
                exact_arm_polish: true,
            });
            let table_rest_pt = Vec3::new(
                -0.22 * seated_build.shoulder_scale,
                -0.12,
                tabletop.center.z
                    + tabletop.half_extents.z
                    + actors[1].bones[IslandBone::LHand as usize].capsule_radius
                    + 0.012,
            );
            constraints.push(IslandConstraint::WorldPin {
                actor: 1,
                bone: IslandBone::LHand,
                local_offset: Vec3::new(0.075 * seated_build.height_scale, 0.0, 0.0),
                world_target: table_rest_pt,
                compliance: 0.0,
                world_rot: None,
                rot_compliance: 0.0,
                exact_limb_polish: true,
            });

            let t0 = Instant::now();
            let tel = solve_island(&mut actors, &constraints, &obstacles, &cfg);
            total_us += t0.elapsed().as_secs_f64() * 1e6;

            if tel.max_pair_contact_err_mm > 3.0 || tel.max_world_pin_err_mm > 3.5 {
                let sh = actors[0].bones[IslandBone::RUpperArm as usize].pos;
                let tg = actors[1].world_point(IslandBone::Head, cheek_local);
                let r_max = actors[0].bones[IslandBone::RForearm as usize].parent_local_offset.length()
                    + actors[0].bones[IslandBone::RHand as usize].parent_local_offset.length();
                eprintln!("  [Arch2 MISS] {} -> {}: hand_err={:.2}mm pin_err={:.2}mm sh->tg={:.3}m max_arm={:.3}m",
                    init_build.name, seated_build.name, tel.max_pair_contact_err_mm, tel.max_world_pin_err_mm,
                    (tg - sh).length(), r_max);
            }
            worst_hand_err_mm = worst_hand_err_mm.max(tel.max_pair_contact_err_mm);
            worst_obb_pen_mm = worst_obb_pen_mm.max(tel.max_obb_penetration_mm);
            worst_pin_err_mm = worst_pin_err_mm.max(tel.max_world_pin_err_mm);
            worst_elbow_twist_deg = worst_elbow_twist_deg.max(tel.max_elbow_twist_deg);
        }

        let avg_us = total_us / extreme_pairs.len() as f64;
        eprintln!(
            "[Spike 0.3 Archetype 2 — Seated+Table OBB] avg={avg_us:.1} us | worst_hand={worst_hand_err_mm:.2} mm | worst_obb_pen={worst_obb_pen_mm:.2} mm | worst_pin={worst_pin_err_mm:.2} mm | worst_elbow_twist={worst_elbow_twist_deg:.3} deg"
        );
        assert!(worst_hand_err_mm < 3.0, "hand err {worst_hand_err_mm} mm >= 3.0 mm");
        assert!(worst_obb_pen_mm < 2.5, "table OBB pen {worst_obb_pen_mm} mm");
        assert!(worst_pin_err_mm < 3.5, "seat/foot pin err {worst_pin_err_mm} mm");
        assert!(worst_elbow_twist_deg < 0.2, "elbow twist {worst_elbow_twist_deg} deg");
    }

    #[test]
    fn spike03_archetype3_three_actor_corridor_bodywrap_and_oral() {
        let cfg = IslandSolverConfig::default();
        let trios = [
            (BodyBuildSpec::SKINNY_5_0, BodyBuildSpec::HEAVY_6_5, BodyBuildSpec::ARTHUR_5_11),
            (BodyBuildSpec::AVG_FEMALE_5_5, BodyBuildSpec::ARTHUR_5_11, BodyBuildSpec::HEAVY_6_5),
            (BodyBuildSpec::HEAVY_6_5, BodyBuildSpec::SKINNY_5_0, BodyBuildSpec::TALL_ATHLETIC_6_2),
        ];

        let mut worst_corridor_err_mm = 0.0f32;
        let mut worst_wrap_err_mm = 0.0f32;
        let mut worst_pin_err_mm = 0.0f32;
        let mut worst_torso_pen_mm = 0.0f32;
        let mut worst_elbow_twist_deg = 0.0f32;
        let mut min_septum_mm = f32::MAX;
        let mut total_us = 0.0f64;
        let mut runs = 0usize;

        for (recv_b, rear_b, front_b) in trios {
            for (corridor_kind, depth_frac) in [
                (CorridorKind::Vaginal, 0.72f32),
                (CorridorKind::Anal, 0.65f32),
            ] {
            let mut constraints = Vec::new();
            let mut recv = IslandActor::from_build(recv_b, Vec3::ZERO, 0.0, false);
            setup_kneeling_actor(&mut recv, 0, 0.0, 1.15, &mut constraints);

            // Pre-Flight Staging Solver: adapt taller kneeling receiver's thigh angle so pelvis height
            // naturally matches a shorter rear partner (keeps knees 100% pinned on floor, zero per-pair tweaks!).
            let rear_thigh_z = 0.445 * rear_b.height_scale + 0.052 * rear_b.girth_scale;
            let recv_pel_z = recv.bones[IslandBone::Pelvis as usize].pos.z;
            if recv_pel_z > rear_thigh_z + 0.04 {
                let target_dz = recv_pel_z - (rear_thigh_z + 0.02);
                recv.bones[IslandBone::Pelvis as usize].pos.z -= target_dz;
                recv.bones[IslandBone::Pelvis as usize].pos.y += target_dz * 0.9;
                let lk = recv.bones[IslandBone::LCalf as usize].pos;
                let rk = recv.bones[IslandBone::RCalf as usize].pos;
                let la = recv.world_point(IslandBone::LCalf, recv.bones[IslandBone::LCalf as usize].local_tip);
                let ra = recv.world_point(IslandBone::RCalf, recv.bones[IslandBone::RCalf as usize].local_tip);
                polish_kneeling_knee_pivot(&mut recv, lk, rk, Some(la), Some(ra));
            }
            for (hb, sign) in [(IslandBone::LHand, 1.0f32), (IslandBone::RHand, -1.0f32)] {
                let hp = Vec3::new(
                    sign * 0.20 * recv_b.shoulder_scale,
                    recv.bones[IslandBone::Spine3 as usize].pos.y - 0.10,
                    recv.bones[hb as usize].capsule_radius,
                );
                constraints.push(IslandConstraint::WorldPin {
                    actor: 0,
                    bone: hb,
                    local_offset: Vec3::new(sign * 0.07 * recv_b.height_scale, 0.0, 0.0),
                    world_target: hp,
                    compliance: 0.001,
                    world_rot: None,
                    rot_compliance: 0.0,
                    exact_limb_polish: true,
                });
            }

            // Pre-Flight Staging: compute Actor 1's kneeling Y directly from the target corridor tip
            // (`ShaftBase` belongs `0.85 * shaft_length_m` behind `CorridorTip(depth_frac)`!).
            let rear_corridor = match corridor_kind {
                CorridorKind::Vaginal => recv.vaginal_corridor,
                CorridorKind::Anal => recv.anal_corridor,
                CorridorKind::Oral => recv.oral_corridor,
            };
            let (tip_loc, _) = rear_corridor.sample_local(depth_frac);
            let tip_w = recv.world_point(IslandBone::Pelvis, tip_loc);
            let rear_y = tip_w.y + 0.105 * rear_b.girth_scale + rear_b.shaft_length_m * 0.72;
            let mut rear =
                IslandActor::from_build(rear_b, Vec3::new(0.0, rear_y, 0.0), 0.0, true);
            setup_kneeling_actor(&mut rear, 1, 0.0, 0.22, &mut constraints);

            // Pre-Flight Staging: compute Actor 2's kneeling Y directly from receiver's oral tip!
            let (oral_tip_loc, _) = recv.oral_corridor.sample_local(0.55);
            let oral_tip_w = recv.world_point(IslandBone::Head, oral_tip_loc);
            let front_y = oral_tip_w.y - (0.105 * front_b.girth_scale + front_b.shaft_length_m * 0.80);
            let mut front = IslandActor::from_build(
                front_b,
                Vec3::new(0.0, front_y, 0.0),
                std::f32::consts::PI,
                true,
            );
            setup_kneeling_actor(&mut front, 2, 0.0, 0.12, &mut constraints);

            let oral_corridor = recv.oral_corridor;

                constraints.push(IslandConstraint::CorridorTrack {
                    actor_driver: 1,
                    actor_receiver: 0,
                    corridor: rear_corridor,
                    depth_frac,
                    compliance: 0.0002,
                });
                constraints.push(IslandConstraint::CorridorTrack {
                    actor_driver: 2,
                    actor_receiver: 0,
                    corridor: oral_corridor,
                    depth_frac: 0.55,
                    compliance: 0.0004,
                });
                for (hb, sign) in [(IslandBone::LHand, 1.0f32), (IslandBone::RHand, -1.0f32)] {
                    constraints.push(IslandConstraint::PairContact {
                        actor_a: 1,
                        bone_a: hb,
                        local_a: Vec3::new(sign * 0.07 * rear_b.height_scale, 0.0, 0.0),
                        actor_b: 0,
                        bone_b: IslandBone::Pelvis,
                        local_b: Vec3::new(
                            sign * 0.145 * recv_b.hip_scale * recv_b.girth_scale,
                            0.0,
                            0.02,
                        ),
                        target_distance: 0.0,
                        compliance: 0.0005,
                        align_axes: None,
                        exact_arm_polish: true,
                    });
                }
                constraints.push(IslandConstraint::PairContact {
                    actor_a: 2,
                    bone_a: IslandBone::RHand,
                    local_a: Vec3::new(-0.07 * front_b.height_scale, 0.0, 0.0),
                    actor_b: 0,
                    bone_b: IslandBone::Head,
                    local_b: Vec3::new(0.0, 0.0, 0.11 * recv_b.height_scale),
                    target_distance: 0.0,
                    compliance: 0.0005,
                    align_axes: None,
                    exact_arm_polish: true,
                });

                let mut actors = [recv, rear, front];
                let t0 = Instant::now();
                let tel = solve_island(&mut actors, &constraints, &[], &cfg);
                total_us += t0.elapsed().as_secs_f64() * 1e6;
                runs += 1;

                if tel.max_corridor_radial_err_mm > 3.0 || tel.max_pair_contact_err_mm > 3.0 {
                    let p0_r = actors[1].bones[IslandBone::ShaftBase as usize].pos;
                    let (er, _) = rear_corridor.sample_local(depth_frac);
                    let tr = actors[0].world_point(rear_corridor.anchor_bone, er);
                    let p0_o = actors[2].bones[IslandBone::ShaftBase as usize].pos;
                    let (eo, _) = oral_corridor.sample_local(0.55);
                    let to = actors[0].world_point(oral_corridor.anchor_bone, eo);
                    eprintln!("  [Arch3 MISS] ({},{},{}) {:?}: corr={:.1}mm wrap={:.1}mm pin={:.1}mm | rear_d={:.3}m(shaft={:.3}) oral_d={:.3}m(shaft={:.3})",
                        recv_b.name, rear_b.name, front_b.name, corridor_kind,
                        tel.max_corridor_radial_err_mm, tel.max_pair_contact_err_mm, tel.max_world_pin_err_mm,
                        (tr - p0_r).length(), rear_b.shaft_length_m, (to - p0_o).length(), front_b.shaft_length_m);
                }
                worst_corridor_err_mm = worst_corridor_err_mm.max(tel.max_corridor_radial_err_mm);
                worst_wrap_err_mm = worst_wrap_err_mm.max(tel.max_pair_contact_err_mm);
                worst_pin_err_mm = worst_pin_err_mm.max(tel.max_world_pin_err_mm);
                worst_torso_pen_mm = worst_torso_pen_mm.max(tel.max_inter_actor_torso_pen_mm);
                worst_elbow_twist_deg = worst_elbow_twist_deg.max(tel.max_elbow_twist_deg);
                min_septum_mm = min_septum_mm.min(tel.min_septum_clearance_mm);

                assert!(tel.drivers.oral_open > 0.5, "oral driver did not fire");
                match corridor_kind {
                    CorridorKind::Vaginal => assert!(tel.drivers.vaginal_dilate > 0.5),
                    CorridorKind::Anal => assert!(tel.drivers.anal_dilate > 0.5),
                    CorridorKind::Oral => {}
                }
            }
        }

        let avg_us = total_us / runs as f64;
        eprintln!(
            "[Spike 0.3 Archetype 3 — 3-Actor Corridor+Wrap+Oral] avg={avg_us:.1} us | worst_corridor={worst_corridor_err_mm:.2} mm | worst_wrap={worst_wrap_err_mm:.2} mm | worst_knee/hand_pin={worst_pin_err_mm:.2} mm | min_septum={min_septum_mm:.1} mm | torso_pen={worst_torso_pen_mm:.2} mm | worst_elbow_twist={worst_elbow_twist_deg:.3} deg"
        );
        assert!(
            worst_corridor_err_mm < 3.0,
            "corridor err {worst_corridor_err_mm} mm >= 3.0 mm"
        );
        assert!(worst_wrap_err_mm < 3.0, "wrap err {worst_wrap_err_mm} mm >= 3.0 mm");
        assert!(
            min_septum_mm >= SEPTUM_MIN_DILATED_MM,
            "septum {min_septum_mm} mm < {SEPTUM_MIN_DILATED_MM} mm"
        );
        assert!(worst_elbow_twist_deg < 0.2, "elbow twist {worst_elbow_twist_deg} deg");
        assert!(worst_torso_pen_mm < 2.5, "torso pen {worst_torso_pen_mm} mm");
    }
}
