//! Micro-life procedural animation: priority [`GazeArbiter`] (social gaze triangle,
//! ballistic 300–500°/s saccades, fixation microsaccades, VOR, Neog eyelid-follow,
//! Trutoiu asymmetric blinks + ~80% blink-on-head-turn, clean lease/authored-track yielding)
//! and unified 5-axis [`AffectState`] with closed-loop partner coupling, phase-continuous
//! full-chain breathing (spine + clavicle + `-0.55×` neck counter-stabilization),
//! micro-expressions, adaptive spring damping, and [`FoleyParams`] telemetry.

use std::f32::consts::{PI, TAU};

use backlot_bridge::{
    bones::{
        resolve_bone_id, SKEL_NECK_1, SKEL_PELVIS, SKEL_SPINE1,
        SKEL_SPINE2, SKEL_SPINE3,
    },
    BonePoseOverride, EntityHandle, TransformPod,
};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    lease::{EntityLeaseRegistry, LeaseScope},
    subtle_contact::{adaptive_damping_ratio, log_micro_velocity},
};

/// Trutoiu asymmetric blink envelope phase durations (seconds):
/// fast closure (`65 ms`), brief closed hold (`15 ms`), slower opening (`140 ms`).
pub const TRUTOIU_BLINK_CLOSE_SEC: f32 = 0.065;
pub const TRUTOIU_BLINK_HOLD_SEC: f32 = 0.015;
pub const TRUTOIU_BLINK_OPEN_SEC: f32 = 0.140;
pub const TRUTOIU_BLINK_TOTAL_SEC: f32 =
    TRUTOIU_BLINK_CLOSE_SEC + TRUTOIU_BLINK_HOLD_SEC + TRUTOIU_BLINK_OPEN_SEC;

/// Target blink-on-head-turn probability (`80%`, centered inside the `75–85%` physiological band).
pub const BLINK_ON_HEAD_TURN_PROB: f32 = 0.80;
/// Head turn angular velocity threshold (`90 deg/s`) or turn delta (`20 deg`) triggering coordinated blink.
pub const HEAD_TURN_BLINK_VEL_DEG_S: f32 = 90.0;
pub const HEAD_TURN_BLINK_DELTA_DEG: f32 = 20.0;

/// Counter-stabilization factor applied to `SKEL_Neck_1` during full-chain breathing (`-0.55×`).
pub const NECK_BREATH_COUNTER_STABILIZATION: f32 = -0.55;

/// Target vertex in the social gaze triangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GazeTriangleTarget {
    #[default]
    LeftEye,
    RightEye,
    MouthOrContact,
    BriefGlanceAway,
}

/// World-space social gaze landmarks on a partner (or scene focal region).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SocialGazeLandmarks {
    pub left_eye_world: Vec3,
    pub right_eye_world: Vec3,
    pub mouth_or_contact_world: Vec3,
    /// Optional explicit gaze-away world point (if `None`, synthesized laterally).
    pub glance_away_world: Option<Vec3>,
}

/// Output of one [`GazeArbiter::step_into`] evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GazeArbiterOutput {
    /// `true` when yielded cleanly to an active `GazeAndSpeech` lease or authored facial track.
    pub yielded: bool,
    pub active_target: GazeTriangleTarget,
    /// Smoothed eye gaze yaw/pitch in head-local frame (degrees).
    pub eye_yaw_deg: f32,
    pub eye_pitch_deg: f32,
    /// Instantaneous saccade angular speed (deg/s; peaks in `300..=500 deg/s` during ballistic saccades).
    pub saccade_speed_deg_s: f32,
    pub saccade_active: bool,
    /// Trutoiu blink closure weight (`0.0` = open, `1.0` = closed).
    pub blink_weight: f32,
    /// Neog eyelid-follow upper lid drop (`0.0..=1.0`, increases when looking downward).
    pub upper_eyelid_drop: f32,
    /// Combined upper eyelid closure (`max(blink_weight, upper_eyelid_drop)`).
    pub effective_upper_lid_close: f32,
    /// Subtle lower eyelid lift (`0.0..=0.35`).
    pub lower_eyelid_lift: f32,
    /// Resolved world-space gaze target (for `SceneCommand::SetGazeTarget` when not yielded).
    pub world_gaze_target: [f32; 3],
    pub gaze_weight: f32,
}

/// Deterministic splitmix64 step returning uniform `f32` in `[0.0, 1.0)`.
#[inline]
fn next_unit_f32(state: &mut u64) -> f32 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    ((z >> 40) as u32) as f32 / (1u32 << 24) as f32
}

/// Evaluate Trutoiu asymmetric blink envelope at elapsed blink time `t_sec` (`0.0..=TOTAL`).
pub fn eval_trutoiu_blink_envelope(t_sec: f32) -> f32 {
    if !t_sec.is_finite() || t_sec <= 0.0 || t_sec >= TRUTOIU_BLINK_TOTAL_SEC {
        return 0.0;
    }
    if t_sec < TRUTOIU_BLINK_CLOSE_SEC {
        // Fast accelerating closure (sine-squared ease-in-out).
        let u = (t_sec / TRUTOIU_BLINK_CLOSE_SEC).clamp(0.0, 1.0);
        let s = (u * PI * 0.5).sin();
        s * s
    } else if t_sec < TRUTOIU_BLINK_CLOSE_SEC + TRUTOIU_BLINK_HOLD_SEC {
        1.0
    } else {
        // Slower exponential-like opening tail (`140 ms > 2 * 65 ms` closure).
        let u = ((t_sec - TRUTOIU_BLINK_CLOSE_SEC - TRUTOIU_BLINK_HOLD_SEC)
            / TRUTOIU_BLINK_OPEN_SEC)
            .clamp(0.0, 1.0);
        let remain = 1.0 - u;
        remain * remain * (3.0 - 2.0 * remain)
    }
}

/// Priority per-actor gaze, saccade, VOR, eyelid-follow, and blink arbiter (zero steady-state allocs).
#[derive(Debug, Clone)]
pub struct GazeArbiter {
    rng_state: u64,
    active_target: GazeTriangleTarget,
    fixation_timer_sec: f32,
    fixation_duration_sec: f32,
    /// Current eye gaze angles in head-local frame (degrees).
    eye_yaw_deg: f32,
    eye_pitch_deg: f32,
    /// Active ballistic saccade state (`start -> end` over `duration_sec`).
    saccade_active: bool,
    saccade_elapsed_sec: f32,
    saccade_duration_sec: f32,
    saccade_start_yaw_deg: f32,
    saccade_start_pitch_deg: f32,
    saccade_end_yaw_deg: f32,
    saccade_end_pitch_deg: f32,
    saccade_peak_speed_deg_s: f32,
    /// Fixation microsaccade phase accumulator.
    microsaccade_phase_rad: f32,
    /// Previous head rotation for VOR & head-turn blink detection.
    prev_head_rot: Option<Quat>,
    head_turn_accum_deg: f32,
    head_turn_cooldown_sec: f32,
    /// Blink state machine.
    blink_active: bool,
    blink_elapsed_sec: f32,
    spontaneous_blink_countdown_sec: f32,
    /// Pre-resolved facial bone IDs (zero hashing per tick).
    bone_l_eye: u16,
    bone_r_eye: u16,
    bone_l_eyelid_upper: u16,
    bone_r_eyelid_upper: u16,
    bone_l_eyelid_lower: u16,
    bone_r_eyelid_lower: u16,
}

impl GazeArbiter {
    pub fn new(actor_seed: u64) -> Self {
        let mut rng_state = actor_seed ^ 0x517C_C1B7_2722_0A95;
        let first_blink = 2.4 + next_unit_f32(&mut rng_state) * 2.6;
        let first_fix = 1.1 + next_unit_f32(&mut rng_state) * 1.1;
        Self {
            rng_state,
            active_target: GazeTriangleTarget::LeftEye,
            fixation_timer_sec: 0.0,
            fixation_duration_sec: first_fix,
            eye_yaw_deg: 0.0,
            eye_pitch_deg: 0.0,
            saccade_active: false,
            saccade_elapsed_sec: 0.0,
            saccade_duration_sec: 0.04,
            saccade_start_yaw_deg: 0.0,
            saccade_start_pitch_deg: 0.0,
            saccade_end_yaw_deg: 0.0,
            saccade_end_pitch_deg: 0.0,
            saccade_peak_speed_deg_s: 380.0,
            microsaccade_phase_rad: 0.0,
            prev_head_rot: None,
            head_turn_accum_deg: 0.0,
            head_turn_cooldown_sec: 0.0,
            blink_active: false,
            blink_elapsed_sec: 0.0,
            spontaneous_blink_countdown_sec: first_blink,
            bone_l_eye: resolve_bone_id("FACIAL_L_Eye"),
            bone_r_eye: resolve_bone_id("FACIAL_R_Eye"),
            bone_l_eyelid_upper: resolve_bone_id("FACIAL_L_EyelidUpper"),
            bone_r_eyelid_upper: resolve_bone_id("FACIAL_R_EyelidUpper"),
            bone_l_eyelid_lower: resolve_bone_id("FACIAL_L_EyelidLower"),
            bone_r_eyelid_lower: resolve_bone_id("FACIAL_R_EyelidLower"),
        }
    }

    pub fn active_target(&self) -> GazeTriangleTarget {
        self.active_target
    }

    /// Manually trigger a Trutoiu blink if not already mid-blink.
    pub fn trigger_blink(&mut self) {
        if !self.blink_active {
            self.blink_active = true;
            self.blink_elapsed_sec = 0.0;
        }
    }

    fn choose_next_triangle_target(&mut self, arousal: f32) -> (GazeTriangleTarget, f32) {
        let r = next_unit_f32(&mut self.rng_state);
        let arousal_n = arousal.clamp(0.0, 1.0);
        // Social gaze triangle: LeftEye -> RightEye -> MouthOrContact -> BriefGlanceAway
        // Higher arousal biases slightly more attention toward MouthOrContact and fewer glances away.
        let next = match self.active_target {
            GazeTriangleTarget::LeftEye => {
                if r < 0.58 {
                    GazeTriangleTarget::RightEye
                } else if r < 0.85 + 0.10 * arousal_n {
                    GazeTriangleTarget::MouthOrContact
                } else {
                    GazeTriangleTarget::BriefGlanceAway
                }
            }
            GazeTriangleTarget::RightEye => {
                if r < 0.45 {
                    GazeTriangleTarget::LeftEye
                } else if r < 0.80 + 0.12 * arousal_n {
                    GazeTriangleTarget::MouthOrContact
                } else {
                    GazeTriangleTarget::BriefGlanceAway
                }
            }
            GazeTriangleTarget::MouthOrContact => {
                if r < 0.42 {
                    GazeTriangleTarget::LeftEye
                } else if r < 0.84 {
                    GazeTriangleTarget::RightEye
                } else {
                    GazeTriangleTarget::BriefGlanceAway
                }
            }
            GazeTriangleTarget::BriefGlanceAway => {
                if r < 0.50 {
                    GazeTriangleTarget::LeftEye
                } else {
                    GazeTriangleTarget::RightEye
                }
            }
        };

        let dwell = match next {
            GazeTriangleTarget::BriefGlanceAway => 0.35 + next_unit_f32(&mut self.rng_state) * 0.40,
            GazeTriangleTarget::MouthOrContact => 0.90 + next_unit_f32(&mut self.rng_state) * 1.10,
            GazeTriangleTarget::LeftEye | GazeTriangleTarget::RightEye => {
                1.00 + next_unit_f32(&mut self.rng_state) * 1.35
            }
        };
        (next, dwell)
    }

    fn start_ballistic_saccade(&mut self, dest_yaw_deg: f32, dest_pitch_deg: f32) {
        let dy = dest_yaw_deg - self.eye_yaw_deg;
        let dp = dest_pitch_deg - self.eye_pitch_deg;
        let amp_deg = dy.hypot(dp);
        if amp_deg < 1.2 {
            return;
        }
        // Main-sequence ballistic saccade peak velocity strictly in 300..=500 deg/s.
        let peak_speed = (300.0 + (amp_deg / 30.0).clamp(0.0, 1.0) * 200.0).clamp(300.0, 500.0);
        // Smoothstep-derivative peak is 1.5x average speed => duration = 1.5 * amp / peak_speed.
        let dur = (1.5 * amp_deg / peak_speed).clamp(0.015, 0.14);
        self.saccade_active = true;
        self.saccade_elapsed_sec = 0.0;
        self.saccade_duration_sec = dur;
        self.saccade_start_yaw_deg = self.eye_yaw_deg;
        self.saccade_start_pitch_deg = self.eye_pitch_deg;
        self.saccade_end_yaw_deg = dest_yaw_deg;
        self.saccade_end_pitch_deg = dest_pitch_deg;
        self.saccade_peak_speed_deg_s = peak_speed;
    }

    /// Step gaze arbitration into `out_overrides` with **zero steady-state heap allocations**.
    ///
    /// Automatically yields cleanly when `leases` holds `LeaseScope::GazeAndSpeech` on `actor`
    /// OR when `authored_facial_track_active` is `true`.
    #[allow(clippy::too_many_arguments)]
    pub fn step_into(
        &mut self,
        actor: EntityHandle,
        head_world: TransformPod,
        landmarks: &SocialGazeLandmarks,
        affect: &AffectState,
        leases: Option<&EntityLeaseRegistry>,
        authored_facial_track_active: bool,
        dt: f32,
        out_overrides: &mut Vec<BonePoseOverride>,
    ) -> GazeArbiterOutput {
        out_overrides.clear();
        let safe_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            0.0
        };

        let lease_blocks =
            leases.is_some_and(|reg| reg.has_scope(actor, LeaseScope::GazeAndSpeech));
        if lease_blocks || authored_facial_track_active {
            self.prev_head_rot = Some(head_world.rotation_quat());
            return GazeArbiterOutput {
                yielded: true,
                active_target: self.active_target,
                gaze_weight: 0.0,
                ..Default::default()
            };
        }

        let head_pos = head_world.position_vec3();
        let head_rot = head_world.rotation_quat();

        // 1. VOR (Vestibulo-Ocular Reflex) + 75-85% Blink-on-Head-Turn detector.
        if self.head_turn_cooldown_sec > 0.0 {
            self.head_turn_cooldown_sec = (self.head_turn_cooldown_sec - safe_dt).max(0.0);
        }
        if let Some(prev_q) = self.prev_head_rot {
            let delta_q = (prev_q.inverse() * head_rot).normalize();
            let (dpitch_rad, _droll_rad, dyaw_rad) = delta_q.to_euler(EulerRot::XYZ);
            let head_dyaw_deg = dyaw_rad.to_degrees();
            let head_dpitch_deg = dpitch_rad.to_degrees();
            // VOR counter-rotates eye angles opposite to head motion so fixation holds steady!
            self.eye_yaw_deg = (self.eye_yaw_deg - head_dyaw_deg).clamp(-35.0, 35.0);
            self.eye_pitch_deg = (self.eye_pitch_deg - head_dpitch_deg).clamp(-30.0, 25.0);

            let step_deg = prev_q.angle_between(head_rot).to_degrees();
            let ang_vel_deg_s = if safe_dt > 1e-5 {
                step_deg / safe_dt
            } else {
                0.0
            };
            if step_deg > 0.3 {
                self.head_turn_accum_deg += step_deg;
            } else {
                self.head_turn_accum_deg *= (1.0 - safe_dt * 6.0).clamp(0.0, 1.0);
            }

            let rapid_head_turn = (ang_vel_deg_s >= HEAD_TURN_BLINK_VEL_DEG_S
                || self.head_turn_accum_deg >= HEAD_TURN_BLINK_DELTA_DEG)
                && self.head_turn_cooldown_sec <= 0.0;
            if rapid_head_turn {
                self.head_turn_accum_deg = 0.0;
                self.head_turn_cooldown_sec = 0.55;
                if next_unit_f32(&mut self.rng_state) < BLINK_ON_HEAD_TURN_PROB {
                    self.trigger_blink();
                }
            }
        }
        self.prev_head_rot = Some(head_rot);

        // 2. Social gaze triangle timer.
        self.fixation_timer_sec += safe_dt;
        if self.fixation_timer_sec >= self.fixation_duration_sec {
            self.fixation_timer_sec = 0.0;
            let (next_t, next_dur) = self.choose_next_triangle_target(affect.arousal);
            self.active_target = next_t;
            self.fixation_duration_sec = next_dur;
        }

        // Resolve desired target world position for current triangle vertex.
        let target_world = match self.active_target {
            GazeTriangleTarget::LeftEye => landmarks.left_eye_world,
            GazeTriangleTarget::RightEye => landmarks.right_eye_world,
            GazeTriangleTarget::MouthOrContact => landmarks.mouth_or_contact_world,
            GazeTriangleTarget::BriefGlanceAway => {
                landmarks.glance_away_world.unwrap_or_else(|| {
                    // Glance 22 deg laterally & slightly down from eyes.
                    let side = if (self.rng_state & 1) == 0 { 1.0 } else { -1.0 };
                    head_pos + head_rot * Vec3::new(side * 0.42, -1.0, -0.10)
                })
            }
        };

        // Project desired world target into head-local frame (`-Y` forward, `+X` left, `+Z` up).
        let to_target_local = head_rot.inverse() * (target_world - head_pos);
        let forward_dist = (-to_target_local.y).max(0.05);
        let desired_yaw_deg = to_target_local
            .x
            .atan2(forward_dist)
            .to_degrees()
            .clamp(-35.0, 35.0);
        let desired_pitch_deg = to_target_local
            .z
            .atan2(forward_dist.hypot(to_target_local.x))
            .to_degrees()
            .clamp(-30.0, 25.0);

        // 3. Ballistic saccade (300..500 deg/s) vs fixation pursuit + microsaccades.
        let err_deg = (desired_yaw_deg - self.eye_yaw_deg).hypot(desired_pitch_deg - self.eye_pitch_deg);
        if !self.saccade_active && err_deg >= 3.5 {
            self.start_ballistic_saccade(desired_yaw_deg, desired_pitch_deg);
        }

        let saccade_speed_deg_s;
        if self.saccade_active {
            self.saccade_elapsed_sec += safe_dt;
            let u = (self.saccade_elapsed_sec / self.saccade_duration_sec.max(1e-3)).clamp(0.0, 1.0);
            let s = u * u * (3.0 - 2.0 * u);
            let ds_du = 6.0 * u * (1.0 - u); // peak 1.5 at u = 0.5
            let amp = (self.saccade_end_yaw_deg - self.saccade_start_yaw_deg)
                .hypot(self.saccade_end_pitch_deg - self.saccade_start_pitch_deg);
            saccade_speed_deg_s = (amp * ds_du / self.saccade_duration_sec.max(1e-3))
                .min(self.saccade_peak_speed_deg_s);
            self.eye_yaw_deg = self.saccade_start_yaw_deg
                + (self.saccade_end_yaw_deg - self.saccade_start_yaw_deg) * s;
            self.eye_pitch_deg = self.saccade_start_pitch_deg
                + (self.saccade_end_pitch_deg - self.saccade_start_pitch_deg) * s;
            if u >= 1.0 {
                self.saccade_active = false;
            }
        } else {
            // Smooth fixation tracking + physiological microsaccades (0.15..0.45 deg).
            let track_k = 1.0 - (-safe_dt * 18.0).exp();
            self.eye_yaw_deg += (desired_yaw_deg - self.eye_yaw_deg) * track_k;
            self.eye_pitch_deg += (desired_pitch_deg - self.eye_pitch_deg) * track_k;
            self.microsaccade_phase_rad =
                (self.microsaccade_phase_rad + safe_dt * TAU * 2.7).rem_euclid(TAU);
            saccade_speed_deg_s = 0.0;
        }

        let micro_yaw = if self.saccade_active {
            0.0
        } else {
            0.22 * self.microsaccade_phase_rad.sin()
        };
        let micro_pitch = if self.saccade_active {
            0.0
        } else {
            0.16 * (self.microsaccade_phase_rad * 1.618).cos()
        };
        let final_yaw_deg = (self.eye_yaw_deg + micro_yaw).clamp(-35.0, 35.0);
        let final_pitch_deg = (self.eye_pitch_deg + micro_pitch).clamp(-30.0, 25.0);

        // 4. Trutoiu asymmetric blink state machine (spontaneous + head-turn triggered).
        let blink_weight = if self.blink_active {
            self.blink_elapsed_sec += safe_dt;
            let w = eval_trutoiu_blink_envelope(self.blink_elapsed_sec);
            if self.blink_elapsed_sec >= TRUTOIU_BLINK_TOTAL_SEC {
                self.blink_active = false;
                self.blink_elapsed_sec = 0.0;
                // Higher fatigue/stress subtly increases spontaneous blink frequency.
                let interval_scale = 1.0 - 0.30 * affect.fatigue.clamp(0.0, 1.0);
                self.spontaneous_blink_countdown_sec =
                    (2.2 + next_unit_f32(&mut self.rng_state) * 2.8) * interval_scale;
            }
            w
        } else {
            self.spontaneous_blink_countdown_sec -= safe_dt;
            if self.spontaneous_blink_countdown_sec <= 0.0 {
                self.trigger_blink();
            }
            0.0
        };

        // 5. Neog eyelid-follow: looking down smoothly lowers upper lid & slightly lifts lower lid.
        let downward_deg = (-final_pitch_deg).max(0.0);
        let upper_eyelid_drop = (downward_deg / 35.0).clamp(0.0, 0.72);
        let effective_upper_lid_close = blink_weight.max(upper_eyelid_drop);
        let lower_eyelid_lift =
            (0.18 * upper_eyelid_drop + 0.14 * blink_weight + 0.10 * affect.tension.clamp(0.0, 1.0))
                .clamp(0.0, 0.35);

        // Emit eye & eyelid BonePoseOverrides into pre-allocated buffer (6 fixed pushes, 0 allocs!).
        let eye_rot = Quat::from_euler(
            EulerRot::XYZ,
            final_pitch_deg.to_radians(),
            0.0,
            final_yaw_deg.to_radians(),
        )
        .normalize()
        .to_array();
        let upper_lid_rot = Quat::from_rotation_x(-(effective_upper_lid_close * 0.55))
            .normalize()
            .to_array();
        let lower_lid_rot = Quat::from_rotation_x(lower_eyelid_lift * 0.25)
            .normalize()
            .to_array();

        out_overrides.push(BonePoseOverride::new(self.bone_l_eye, None, Some(eye_rot), 1.0));
        out_overrides.push(BonePoseOverride::new(self.bone_r_eye, None, Some(eye_rot), 1.0));
        out_overrides.push(BonePoseOverride::new(
            self.bone_l_eyelid_upper,
            None,
            Some(upper_lid_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            self.bone_r_eyelid_upper,
            None,
            Some(upper_lid_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            self.bone_l_eyelid_lower,
            None,
            Some(lower_lid_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            self.bone_r_eyelid_lower,
            None,
            Some(lower_lid_rot),
            1.0,
        ));

        GazeArbiterOutput {
            yielded: false,
            active_target: self.active_target,
            eye_yaw_deg: final_yaw_deg,
            eye_pitch_deg: final_pitch_deg,
            saccade_speed_deg_s,
            saccade_active: self.saccade_active,
            blink_weight,
            upper_eyelid_drop,
            effective_upper_lid_close,
            lower_eyelid_lift,
            world_gaze_target: target_world.to_array(),
            gaze_weight: 1.0,
        }
    }
}

/// Unified 5-axis physiological & affective state driving breathing, micro-expressions,
/// spring damping, gaze biases, and audio [`FoleyParams`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AffectState {
    /// Physical effort / respiratory drive (`0.0..=1.0`).
    pub exertion: f32,
    /// Autonomic physiological arousal (`0.0..=1.0`).
    pub arousal: f32,
    /// Muscular / emotional tension (`0.0..=1.0`).
    pub tension: f32,
    /// Affective valence (`-1.0` = distressed/negative, `0.0` = neutral, `+1.0` = warm/positive).
    pub valence: f32,
    /// Cumulative fatigue (`0.0..=1.0`).
    pub fatigue: f32,
}

impl Default for AffectState {
    fn default() -> Self {
        Self {
            exertion: 0.10,
            arousal: 0.15,
            tension: 0.10,
            valence: 0.25,
            fatigue: 0.05,
        }
    }
}

/// Real-time partner kinematics & rhythm signals feeding closed-loop affect entrainment.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PartnerAffectSignals {
    pub speed_mps: f32,
    pub cadence_hz: f32,
    pub is_paused: bool,
    pub arousal: f32,
    pub breathing_phase_rad: f32,
    pub contact_pressure: f32,
}

/// Audio/haptic foley telemetry emitted cleanly each tick from [`AffectState`] + breathing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct FoleyParams {
    pub breath_rate_hz: f32,
    pub breath_intensity: f32,
    pub inhale_phase: f32,
    pub is_exhaling: bool,
    pub skin_rub_intensity: f32,
    pub cloth_rustle_intensity: f32,
    pub vocal_effort: f32,
    pub heart_rate_bpm: f32,
}

impl AffectState {
    /// Advance all 5 affect axes with smooth closed-loop partner coupling.
    ///
    /// Partner velocity & cadence entrain arousal/exertion upward smoothly; partner pauses
    /// allow natural respiratory settling rather than hard step drops.
    #[allow(clippy::too_many_arguments)]
    pub fn step_coupled(
        &mut self,
        own_speed_mps: f32,
        own_cadence_hz: f32,
        stamina_norm: f32,
        stress_norm: f32,
        engagement_norm: f32,
        partner: Option<PartnerAffectSignals>,
        dt: f32,
    ) {
        if !dt.is_finite() || dt <= 1e-6 {
            return;
        }
        let clamp01 = |v: f32, fb: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { fb };
        let own_v = log_micro_velocity(own_speed_mps).clamp(0.0, 1.0);
        let own_cad = (own_cadence_hz.max(0.0) / 3.0).clamp(0.0, 1.0);
        let stamina = clamp01(stamina_norm, 0.8);
        let stress = clamp01(stress_norm, 0.15);
        let engagement = clamp01(engagement_norm, 0.5);

        let (p_v, p_cad, p_arousal, p_press, p_paused) = match partner {
            Some(p) => (
                log_micro_velocity(p.speed_mps).clamp(0.0, 1.0),
                (p.cadence_hz.max(0.0) / 3.0).clamp(0.0, 1.0),
                clamp01(p.arousal, 0.15),
                clamp01(p.contact_pressure, 0.0),
                p.is_paused,
            ),
            None => (0.0, 0.0, self.arousal, 0.0, false),
        };

        let target_exertion = if p_paused {
            (0.25 * own_v + 0.20 * (1.0 - stamina) + 0.15 * stress).clamp(0.05, 0.85)
        } else {
            (0.35 * own_v + 0.30 * p_v + 0.20 * own_cad.max(p_cad) + 0.25 * (1.0 - stamina))
                .clamp(0.0, 1.0)
        };

        let target_arousal = if p_paused {
            // Pause sustains lingering warmth while gently softening peak arousal.
            (0.45 * self.arousal + 0.30 * p_arousal + 0.15 * engagement + 0.10 * p_press)
                .clamp(0.05, 0.90)
        } else {
            (0.30 * engagement + 0.28 * p_arousal + 0.22 * p_v + 0.20 * p_press + 0.15 * p_cad)
                .clamp(0.0, 1.0)
        };

        let target_tension =
            (0.55 * stress + 0.25 * target_exertion + 0.20 * (1.0 - p_press) * stress)
                .clamp(0.0, 1.0);
        let target_valence =
            ((engagement * 0.8 + p_press * 0.4) - (stress * 1.1 + self.fatigue * 0.3))
                .clamp(-1.0, 1.0);
        let target_fatigue = (1.0 - stamina).max(self.fatigue * 0.995 + target_exertion * dt * 0.02);

        // Asymmetric physiological time constants: rise faster (~1.2s), recover smoothly (~3.5s).
        let smooth = |cur: f32, target: f32, tau_up: f32, tau_down: f32| -> f32 {
            let tau = if target > cur { tau_up } else { tau_down };
            let k = 1.0 - (-dt / tau).exp();
            cur + (target - cur) * k
        };

        self.exertion = smooth(self.exertion, target_exertion, 1.2, 3.5).clamp(0.0, 1.0);
        self.arousal = smooth(self.arousal, target_arousal, 1.4, 4.0).clamp(0.0, 1.0);
        self.tension = smooth(self.tension, target_tension, 0.9, 2.8).clamp(0.0, 1.0);
        self.valence = smooth(self.valence, target_valence, 1.8, 2.5).clamp(-1.0, 1.0);
        self.fatigue = smooth(self.fatigue, target_fatigue.clamp(0.0, 1.0), 4.0, 8.0).clamp(0.0, 1.0);
    }

    /// Derive instantaneous breathing frequency (Hz) from unified affect (`0.22..0.78 Hz`).
    pub fn breathing_freq_hz(&self) -> f32 {
        let drive = (0.48 * self.exertion + 0.32 * self.arousal + 0.20 * self.tension)
            .clamp(0.0, 1.0);
        0.22 + 0.56 * drive
    }

    /// Recommended spring damping ratio combining adaptive slow-drift damping with tension/fatigue.
    pub fn recommended_spring_damping(&self, speed_mps: f32) -> f32 {
        let base = adaptive_damping_ratio(speed_mps);
        let mod_factor = 1.0 + 0.22 * self.tension.clamp(0.0, 1.0) - 0.12 * self.fatigue.clamp(0.0, 1.0);
        (base * mod_factor).clamp(0.28, 1.25)
    }

    /// Derive zero-allocation micro-expression weights `[(&'static str, f32); 6]` from affect.
    pub fn micro_expressions(&self) -> [(&'static str, f32); 6] {
        let warm = self.valence.max(0.0);
        let distress = (-self.valence).max(0.0);
        [
            ("micro_brow_tension", (0.65 * self.tension + 0.35 * distress).clamp(0.0, 1.0)),
            ("micro_eye_soften", (0.55 * warm + 0.45 * self.arousal).clamp(0.0, 1.0)),
            ("micro_nostril_flare", (0.60 * self.exertion + 0.40 * self.arousal).clamp(0.0, 1.0)),
            ("micro_lip_part", (0.50 * self.exertion + 0.50 * self.arousal).clamp(0.0, 1.0)),
            ("micro_jaw_clench", (0.75 * self.tension + 0.25 * self.exertion).clamp(0.0, 1.0)),
            ("micro_fatigue_droop", self.fatigue.clamp(0.0, 1.0)),
        ]
    }
}

/// Phase-continuous full-chain breathing integrator driving `SKEL_Spine1`, `SKEL_Spine2`,
/// `SKEL_Spine3`, `SKEL_L_Clavicle`, `SKEL_R_Clavicle`, and `SKEL_Neck_1` (`-0.55×`
/// counter-stabilization), plus [`FoleyParams`] telemetry (zero steady-state allocations!).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FullChainBreathingState {
    /// Integrated breathing phase in radians, wrapped smoothly modulo `4π`.
    pub phase_rad: f32,
}

impl FullChainBreathingState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.phase_rad = 0.0;
    }

    /// Advance phase continuously (with optional Kuramoto weak entrainment toward partner phase)
    /// and write all 6 full-chain breathing bone overrides into `out_overrides` with ZERO heap
    /// allocations once `out_overrides` has capacity `>= 6`.
    pub fn step_into(
        &mut self,
        affect: &AffectState,
        partner: Option<PartnerAffectSignals>,
        contact_speed_mps: f32,
        garment_coverage_norm: f32,
        dt: f32,
        out_overrides: &mut Vec<BonePoseOverride>,
    ) -> FoleyParams {
        out_overrides.clear();
        let safe_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            0.0
        };
        if !self.phase_rad.is_finite() {
            self.phase_rad = 0.0;
        }

        let freq_hz = affect.breathing_freq_hz();
        // Weak Kuramoto respiratory entrainment toward partner breathing phase when coupled.
        let entrainment_rad_s = partner.map_or(0.0, |p| {
            if p.breathing_phase_rad.is_finite() {
                0.45 * (p.breathing_phase_rad - self.phase_rad).sin()
            } else {
                0.0
            }
        });
        self.phase_rad =
            (self.phase_rad + (TAU * freq_hz + entrainment_rad_s) * safe_dt).rem_euclid(2.0 * TAU);

        let drive = (0.48 * affect.exertion + 0.35 * affect.arousal + 0.17 * affect.tension)
            .clamp(0.0, 1.0);
        let amp = 0.32 + 0.68 * drive;
        let chest_cycle = 0.5 * (self.phase_rad.sin() + 0.22 * (2.0 * self.phase_rad).sin());
        let sway = (0.5 * self.phase_rad + 0.7).sin() * (1.0 - 0.30 * affect.tension);

        // Spine1 (lower ribcage), Spine2 (mid thoracic), Spine3 (upper chest) pitches in rad.
        let s1_pitch = 0.010 * amp * chest_cycle;
        let s2_pitch = 0.018 * amp * chest_cycle;
        let s3_pitch = 0.024 * amp * chest_cycle;
        let total_spine_pitch = s1_pitch + s2_pitch + s3_pitch;

        // Clavicle rise scales quadratically with higher exertion/arousal (accessory respiratory muscles).
        let clav_scale = (0.25 + 0.75 * drive) * amp;
        let clav_roll = 0.022 * clav_scale * chest_cycle;

        // Neck `-0.55x` counter-stabilization cancels 55% of cumulative thoracic pitch so head stays steady!
        let neck_counter_pitch = NECK_BREATH_COUNTER_STABILIZATION * total_spine_pitch;

        let s1_rot = Quat::from_euler(EulerRot::XYZ, s1_pitch, 0.003 * amp * sway, 0.004 * amp * sway)
            .normalize()
            .to_array();
        let s2_rot = Quat::from_euler(EulerRot::XYZ, s2_pitch, 0.005 * amp * sway, 0.006 * amp * sway)
            .normalize()
            .to_array();
        let s3_rot = Quat::from_euler(EulerRot::XYZ, s3_pitch, -0.004 * amp * sway, 0.007 * amp * sway)
            .normalize()
            .to_array();
        let l_clav_rot = Quat::from_euler(EulerRot::XYZ, 0.0, clav_roll, 0.0)
            .normalize()
            .to_array();
        let r_clav_rot = Quat::from_euler(EulerRot::XYZ, 0.0, -clav_roll, 0.0)
            .normalize()
            .to_array();
        let neck_rot = Quat::from_euler(
            EulerRot::XYZ,
            neck_counter_pitch,
            -0.002 * amp * sway,
            -0.004 * amp * sway,
        )
        .normalize()
        .to_array();

        out_overrides.push(BonePoseOverride::new(
            SKEL_SPINE1,
            Some([0.0, -0.0014 * amp * chest_cycle, 0.0016 * amp * chest_cycle]),
            Some(s1_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            SKEL_SPINE2,
            Some([0.0, -0.0024 * amp * chest_cycle, 0.0028 * amp * chest_cycle]),
            Some(s2_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            SKEL_SPINE3,
            Some([0.0, -0.0034 * amp * chest_cycle, 0.0038 * amp * chest_cycle]),
            Some(s3_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            crate::rig_binding::ARMS[0][0],
            Some([0.0, 0.0, 0.0032 * clav_scale * chest_cycle]),
            Some(l_clav_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            crate::rig_binding::ARMS[1][0],
            Some([0.0, 0.0, 0.0032 * clav_scale * chest_cycle]),
            Some(r_clav_rot),
            1.0,
        ));
        out_overrides.push(BonePoseOverride::new(
            SKEL_NECK_1,
            None,
            Some(neck_rot),
            1.0,
        ));

        let cycle_norm = (self.phase_rad % TAU) / TAU;
        let is_exhaling = self.phase_rad.cos() < 0.0;
        let v_micro = log_micro_velocity(contact_speed_mps).clamp(0.0, 1.0);
        let p_press = partner.map_or(0.0, |p| p.contact_pressure.clamp(0.0, 1.0));
        let cov = garment_coverage_norm.clamp(0.0, 1.0);

        FoleyParams {
            breath_rate_hz: freq_hz,
            breath_intensity: amp,
            inhale_phase: cycle_norm,
            is_exhaling,
            skin_rub_intensity: (v_micro * (0.4 + 0.6 * p_press) * (1.0 - 0.65 * cov)).clamp(0.0, 1.0),
            cloth_rustle_intensity: (v_micro * cov).clamp(0.0, 1.0),
            vocal_effort: (0.45 * affect.exertion + 0.35 * affect.arousal + 0.20 * affect.tension)
                .clamp(0.0, 1.0),
            heart_rate_bpm: 62.0
                + 58.0 * affect.exertion
                + 32.0 * affect.arousal
                + 13.0 * affect.tension,
        }
    }
}

/// Irrational-ratio multi-harmonic frequency basis preventing periodic repetition across long loops.
#[allow(clippy::approx_constant)]
const ANTI_LOOP_FREQ_RATIOS: [f32; 5] = [
    1.0,
    1.618_034_f32, // golden ratio phi (not yet stable in all std editions without feature gate)
    std::f32::consts::SQRT_2,
    std::f32::consts::E * 0.5,
    std::f32::consts::FRAC_PI_3,
];

/// Bounded amplitude configuration for [`AntiLoopLifeModulator`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AntiLoopLifeConfig {
    /// Maximum tempo drift fraction around `1.0` (`0.06` => `[0.94, 1.06]`).
    pub max_tempo_jitter: f32,
    /// Maximum spine sway angle in degrees (`1.5 deg`).
    pub max_spine_sway_deg: f32,
    /// Maximum unlocked pelvis weight-shift angle in degrees (`1.0 deg`).
    pub max_pelvis_shift_deg: f32,
    /// Base harmonic drift frequency (Hz).
    pub base_freq_hz: f32,
}

impl Default for AntiLoopLifeConfig {
    fn default() -> Self {
        Self {
            max_tempo_jitter: 0.06,
            max_spine_sway_deg: 1.5,
            max_pelvis_shift_deg: 1.0,
            base_freq_hz: 0.13,
        }
    }
}

/// Output sample produced by [`AntiLoopLifeModulator::step_into`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AntiLoopSample {
    /// Playback tempo multiplier strictly bounded in `[0.94, 1.06]`.
    pub tempo_scale: f32,
    /// Breathing depth envelope multiplier in `[0.85, 1.22]` (periodic subtle sighs).
    pub breath_depth_scale: f32,
    /// Bounded thoracic sway `[pitch, roll, yaw]` (radians).
    pub spine_sway_rad: [f32; 3],
    /// Bounded weight-shift `[roll, yaw]` on pelvis (radians, `0.0` when `pelvis_locked`).
    pub pelvis_shift_rad: [f32; 2],
}

impl Default for AntiLoopSample {
    fn default() -> Self {
        Self {
            tempo_scale: 1.0,
            breath_depth_scale: 1.0,
            spine_sway_rad: [0.0; 3],
            pelvis_shift_rad: [0.0; 2],
        }
    }
}

/// Deterministic, non-repeating procedural life modulator using incommensurate harmonic ratios
/// so looping animation clips do not look robotic over long durations, while strictly yielding
/// to locked anatomical contacts and corridors.
#[derive(Debug, Clone)]
pub struct AntiLoopLifeModulator {
    config: AntiLoopLifeConfig,
    phases: [f32; 5],
    sigh_phase: f32,
    sigh_period_hz: f32,
}

impl AntiLoopLifeModulator {
    pub fn new(actor_seed: u64) -> Self {
        Self::with_config(actor_seed, AntiLoopLifeConfig::default())
    }

    pub fn with_config(actor_seed: u64, config: AntiLoopLifeConfig) -> Self {
        let mut rng = actor_seed ^ 0xA24B_AED4_963E_E407;
        let phases = [
            next_unit_f32(&mut rng) * TAU,
            next_unit_f32(&mut rng) * TAU,
            next_unit_f32(&mut rng) * TAU,
            next_unit_f32(&mut rng) * TAU,
            next_unit_f32(&mut rng) * TAU,
        ];
        let sigh_phase = next_unit_f32(&mut rng) * TAU;
        // Physiological subtle sigh envelope roughly every 22–34 seconds (~0.029–0.045 Hz).
        let sigh_period_hz = 0.029 + next_unit_f32(&mut rng) * 0.016;
        Self {
            config,
            phases,
            sigh_phase,
            sigh_period_hz,
        }
    }

    /// Advance non-repeating harmonic oscillators and emit bounded additive posture sway into
    /// `out_overrides` (`SKEL_Spine1`, plus `SKEL_Pelvis` only when `!pelvis_locked`).
    /// Never allocates once `out_overrides` has capacity `>= 2`.
    pub fn step_into(
        &mut self,
        affect: &AffectState,
        contact_lock_factor: f32,
        pelvis_locked: bool,
        dt: f32,
        out_overrides: &mut Vec<BonePoseOverride>,
    ) -> AntiLoopSample {
        out_overrides.clear();
        let safe_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            0.0
        };
        let lock = if contact_lock_factor.is_finite() {
            contact_lock_factor.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let base_freq = if self.config.base_freq_hz.is_finite() && self.config.base_freq_hz > 0.0 {
            self.config.base_freq_hz
        } else {
            0.13
        };
        let arousal_scale = 0.85 + 0.45 * affect.arousal.clamp(0.0, 1.0);

        for (i, &ratio) in ANTI_LOOP_FREQ_RATIOS.iter().enumerate() {
            if !self.phases[i].is_finite() {
                self.phases[i] = 0.0;
            }
            self.phases[i] =
                (self.phases[i] + TAU * base_freq * ratio * arousal_scale * safe_dt).rem_euclid(TAU);
        }
        if !self.sigh_phase.is_finite() {
            self.sigh_phase = 0.0;
        }
        self.sigh_phase = (self.sigh_phase + TAU * self.sigh_period_hz * safe_dt).rem_euclid(TAU);

        let jitter_cap = self.config.max_tempo_jitter.clamp(0.0, 0.06);
        let tempo_wave =
            0.55 * self.phases[0].sin() + 0.30 * self.phases[1].sin() + 0.15 * self.phases[2].cos();
        let tempo_scale = (1.0 + jitter_cap * tempo_wave).clamp(0.94, 1.06);

        // Raised-cosine sigh pulse biased slightly positive (+22% peak) and bounded shallow dip (-15%).
        let sigh_bell = (0.5 - 0.5 * self.sigh_phase.cos()).powi(3);
        let breath_ripple = 0.08 * self.phases[3].sin() + 0.04 * self.phases[4].cos();
        let breath_depth_scale = (0.97 + 0.25 * sigh_bell + breath_ripple).clamp(0.85, 1.22);

        let yield_gain = 1.0 - 0.85 * lock;
        let max_spine_rad = self.config.max_spine_sway_deg.clamp(0.0, 1.5).to_radians();
        let sp_pitch = max_spine_rad
            * yield_gain
            * (0.60 * self.phases[1].sin() + 0.40 * self.phases[3].cos());
        let sp_roll = max_spine_rad
            * yield_gain
            * (0.55 * self.phases[2].sin() + 0.45 * self.phases[4].sin());
        let sp_yaw = max_spine_rad
            * yield_gain
            * (0.65 * self.phases[0].cos() + 0.35 * self.phases[2].cos());

        let spine_rot = Quat::from_euler(EulerRot::XYZ, sp_pitch, sp_roll, sp_yaw)
            .normalize()
            .to_array();
        if sp_pitch.abs() > 1e-6 || sp_roll.abs() > 1e-6 || sp_yaw.abs() > 1e-6 {
            out_overrides.push(BonePoseOverride::new(
                SKEL_SPINE1,
                None,
                Some(spine_rot),
                1.0,
            ));
        }

        let pelvis_shift_rad = if pelvis_locked {
            [0.0, 0.0]
        } else {
            let max_pel_rad = self
                .config
                .max_pelvis_shift_deg
                .clamp(0.0, 1.0)
                .to_radians();
            let p_roll = max_pel_rad
                * yield_gain
                * (0.6 * self.phases[3].sin() + 0.4 * self.phases[0].sin());
            let p_yaw = max_pel_rad
                * yield_gain
                * (0.55 * self.phases[4].cos() + 0.45 * self.phases[1].cos());
            if p_roll.abs() > 1e-6 || p_yaw.abs() > 1e-6 {
                let pel_rot = Quat::from_euler(EulerRot::XYZ, 0.0, p_roll, p_yaw)
                    .normalize()
                    .to_array();
                out_overrides.push(BonePoseOverride::new(
                    SKEL_PELVIS,
                    None,
                    Some(pel_rot),
                    1.0,
                ));
            }
            [p_roll, p_yaw]
        };

        AntiLoopSample {
            tempo_scale,
            breath_depth_scale,
            spine_sway_rad: [sp_pitch, sp_roll, sp_yaw],
            pelvis_shift_rad,
        }
    }
}

#[cfg(test)]
mod tests {
    use backlot_bridge::bones::{SKEL_L_CLAVICLE, SKEL_R_CLAVICLE};
    use super::*;
    use crate::lease::EmergencyReleaseMask;

    #[test]
    fn gaze_arbiter_neog_eyelid_follow_trutoiu_asymmetry_blink_on_head_turn_and_lease_yield() {
        let actor = EntityHandle::new(11, 1);
        let mut arbiter = GazeArbiter::new(42);
        let affect = AffectState::default();
        let mut buf = Vec::with_capacity(8);

        // 1. Trutoiu blink envelope asymmetry: opening (140 ms) > 2 * closing (65 ms).
        const {
            assert!(TRUTOIU_BLINK_OPEN_SEC > 2.0 * TRUTOIU_BLINK_CLOSE_SEC);
        }
        assert!(eval_trutoiu_blink_envelope(0.032) > 0.35);
        assert!((eval_trutoiu_blink_envelope(0.070) - 1.0).abs() < 1e-5);
        assert!(eval_trutoiu_blink_envelope(0.150) > 0.20);
        assert_eq!(eval_trutoiu_blink_envelope(0.250), 0.0);

        // 2. Neog eyelid-follow: target far below head -> downward pitch -> upper eyelid drops smoothly!
        let low_landmarks = SocialGazeLandmarks {
            left_eye_world: Vec3::new(0.03, -0.80, 1.10),
            right_eye_world: Vec3::new(-0.03, -0.80, 1.10),
            mouth_or_contact_world: Vec3::new(0.0, -0.80, 1.00),
            glance_away_world: None,
        };
        let head = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.65), Quat::IDENTITY);
        let mut out_low = GazeArbiterOutput::default();
        for _ in 0..30 {
            out_low = arbiter.step_into(
                actor,
                head,
                &low_landmarks,
                &affect,
                None,
                false,
                1.0 / 60.0,
                &mut buf,
            );
        }
        assert!(out_low.eye_pitch_deg < -15.0, "expected downward pitch, got {}", out_low.eye_pitch_deg);
        assert!(
            out_low.upper_eyelid_drop > 0.40,
            "Neog eyelid-follow must drop upper lid when looking down, got {}",
            out_low.upper_eyelid_drop
        );
        assert_eq!(buf.len(), 6);
        assert_eq!(buf.capacity(), 8, "zero steady-state reallocation");

        // 3. Ballistic saccade speed reaches 300..500 deg/s on large gaze jump!
        let high_landmarks = SocialGazeLandmarks {
            left_eye_world: Vec3::new(0.45, -0.80, 1.95),
            right_eye_world: Vec3::new(0.40, -0.80, 1.95),
            mouth_or_contact_world: Vec3::new(0.42, -0.80, 1.85),
            glance_away_world: None,
        };
        let mut peak_saccade = 0.0f32;
        for _ in 0..10 {
            let o = arbiter.step_into(
                actor,
                head,
                &high_landmarks,
                &affect,
                None,
                false,
                1.0 / 120.0,
                &mut buf,
            );
            peak_saccade = peak_saccade.max(o.saccade_speed_deg_s);
        }
        assert!(
            (280.0..=505.0).contains(&peak_saccade),
            "expected ballistic saccade peak in 300..500 deg/s, got {peak_saccade}"
        );

        // 4. Blink-on-head-turn rate across 200 independent trials falls strictly inside 75–85%!
        let mut triggered = 0usize;
        for trial in 0..200u64 {
            let mut a = GazeArbiter::new(10_000 + trial * 97);
            let h0 = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.65), Quat::IDENTITY);
            let h1 = TransformPod::from_glam(
                Vec3::new(0.0, 0.0, 1.65),
                Quat::from_rotation_z(32.0f32.to_radians()),
            );
            let _ = a.step_into(actor, h0, &high_landmarks, &affect, None, false, 1.0 / 60.0, &mut buf);
            let o1 = a.step_into(actor, h1, &high_landmarks, &affect, None, false, 1.0 / 60.0, &mut buf);
            if o1.blink_weight > 0.0 {
                triggered += 1;
            }
        }
        let rate = triggered as f32 / 200.0;
        assert!(
            (0.75..=0.85).contains(&rate),
            "blink-on-head-turn rate must be in 75-85%, got {:.1}% ({triggered}/200)",
            rate * 100.0
        );

        // 5. Yields cleanly to GazeAndSpeech lease AND authored facial tracks!
        let mut leases = EntityLeaseRegistry::new();
        let mut cmds = Vec::new();
        leases.acquire(
            actor,
            7,
            LeaseScope::GazeAndSpeech,
            10,
            Some(5.0),
            EmergencyReleaseMask::default(),
            &mut cmds,
        );
        let yielded_lease = arbiter.step_into(
            actor,
            head,
            &low_landmarks,
            &affect,
            Some(&leases),
            false,
            1.0 / 60.0,
            &mut buf,
        );
        assert!(yielded_lease.yielded);
        assert!(buf.is_empty());

        let yielded_authored = arbiter.step_into(
            actor,
            head,
            &low_landmarks,
            &affect,
            None,
            true,
            1.0 / 60.0,
            &mut buf,
        );
        assert!(yielded_authored.yielded);
        assert!(buf.is_empty());
    }

    #[test]
    fn unified_affect_partner_coupling_full_chain_breathing_neck_counter_and_perf() {
        let mut affect_a = AffectState::default();
        let mut affect_b = AffectState::default();
        let mut breath_a = FullChainBreathingState::new();
        let mut breath_b = FullChainBreathingState::new();
        let mut gaze_a = GazeArbiter::new(1);
        let mut gaze_b = GazeArbiter::new(2);

        let dt = 1.0 / 60.0;
        let mut overrides_a = Vec::with_capacity(16);
        let mut overrides_b = Vec::with_capacity(16);
        let mut gaze_buf_a = Vec::with_capacity(8);
        let mut gaze_buf_b = Vec::with_capacity(8);

        // Partner B moves briskly -> entrains Partner A's exertion, arousal, and breathing!
        let initial_arousal_a = affect_a.arousal;
        let mut last_foley = FoleyParams::default();
        for _ in 0..90 {
            let sig_b = PartnerAffectSignals {
                speed_mps: 0.75,
                cadence_hz: 1.8,
                is_paused: false,
                arousal: 0.85,
                breathing_phase_rad: breath_b.phase_rad,
                contact_pressure: 0.75,
            };
            affect_a.step_coupled(0.35, 1.5, 0.75, 0.15, 0.80, Some(sig_b), dt);
            affect_b.step_coupled(0.75, 1.8, 0.70, 0.15, 0.85, None, dt);
            last_foley = breath_a.step_into(&affect_a, Some(sig_b), 0.35, 0.2, dt, &mut overrides_a);
            let _ = breath_b.step_into(&affect_b, None, 0.75, 0.2, dt, &mut overrides_b);
        }
        assert!(affect_a.arousal > initial_arousal_a + 0.25);
        assert!(last_foley.heart_rate_bpm > 85.0);
        assert!(last_foley.skin_rub_intensity > 0.15);

        // Verify all 6 bones present and SKEL_Neck_1 has exact -0.55x counter-stabilization pitch!
        assert_eq!(overrides_a.len(), 6);
        let pitch_of = |bid: u16| -> f32 {
            let ov = overrides_a.iter().find(|o| o.bone_id == bid).unwrap();
            let q = Quat::from_array(ov.local_rotation.unwrap());
            q.to_euler(EulerRot::XYZ).0
        };
        let total_spine =
            pitch_of(SKEL_SPINE1) + pitch_of(SKEL_SPINE2) + pitch_of(SKEL_SPINE3);
        let neck_pitch = pitch_of(SKEL_NECK_1);
        assert!(
            (neck_pitch - NECK_BREATH_COUNTER_STABILIZATION * total_spine).abs() < 1e-4,
            "neck pitch {neck_pitch} must equal -0.55 * spine {total_spine}"
        );
        assert!(overrides_a.iter().any(|o| o.bone_id == SKEL_L_CLAVICLE));
        assert!(overrides_a.iter().any(|o| o.bone_id == SKEL_R_CLAVICLE));

        // Zero steady-state allocation & performance check: 2-actor close-up micro-life tick < 0.15 ms!
        let head_a = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.65), Quat::IDENTITY);
        let head_b = TransformPod::from_glam(
            Vec3::new(0.0, -0.50, 1.60),
            Quat::from_rotation_z(PI),
        );
        let lm_a = SocialGazeLandmarks {
            left_eye_world: Vec3::new(0.03, -0.50, 1.60),
            right_eye_world: Vec3::new(-0.03, -0.50, 1.60),
            mouth_or_contact_world: Vec3::new(0.0, -0.50, 1.50),
            glance_away_world: None,
        };
        let lm_b = SocialGazeLandmarks {
            left_eye_world: Vec3::new(-0.03, 0.0, 1.65),
            right_eye_world: Vec3::new(0.03, 0.0, 1.65),
            mouth_or_contact_world: Vec3::new(0.0, 0.0, 1.55),
            glance_away_world: None,
        };

        let cap_oa = overrides_a.capacity();
        let cap_ob = overrides_b.capacity();
        let cap_ga = gaze_buf_a.capacity();
        let cap_gb = gaze_buf_b.capacity();

        let t0 = std::time::Instant::now();
        let iters = 1000usize;
        for _ in 0..iters {
            let sig_b = PartnerAffectSignals {
                speed_mps: 0.25,
                cadence_hz: 1.0,
                is_paused: false,
                arousal: affect_b.arousal,
                breathing_phase_rad: breath_b.phase_rad,
                contact_pressure: 0.5,
            };
            let sig_a = PartnerAffectSignals {
                speed_mps: 0.20,
                cadence_hz: 1.0,
                is_paused: false,
                arousal: affect_a.arousal,
                breathing_phase_rad: breath_a.phase_rad,
                contact_pressure: 0.5,
            };
            affect_a.step_coupled(0.20, 1.0, 0.8, 0.1, 0.7, Some(sig_b), dt);
            affect_b.step_coupled(0.25, 1.0, 0.8, 0.1, 0.7, Some(sig_a), dt);
            let _ = breath_a.step_into(&affect_a, Some(sig_b), 0.2, 0.1, dt, &mut overrides_a);
            let _ = breath_b.step_into(&affect_b, Some(sig_a), 0.2, 0.1, dt, &mut overrides_b);
            let _ = gaze_a.step_into(
                EntityHandle::new(1, 1),
                head_a,
                &lm_a,
                &affect_a,
                None,
                false,
                dt,
                &mut gaze_buf_a,
            );
            let _ = gaze_b.step_into(
                EntityHandle::new(2, 1),
                head_b,
                &lm_b,
                &affect_b,
                None,
                false,
                dt,
                &mut gaze_buf_b,
            );
        }
        let avg_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        assert_eq!(overrides_a.capacity(), cap_oa);
        assert_eq!(overrides_b.capacity(), cap_ob);
        assert_eq!(gaze_buf_a.capacity(), cap_ga);
        assert_eq!(gaze_buf_b.capacity(), cap_gb);
        assert!(
            avg_ms < 0.15,
            "2-actor close-up micro-life tick must stay < 0.15 ms, got {avg_ms:.4} ms"
        );
    }

    #[test]
    fn anti_loop_modulator_is_non_repeating_bounded_and_respects_pelvis_lock() {
        let mut modulator = AntiLoopLifeModulator::new(0xBEEF_1234);
        let affect = AffectState {
            exertion: 0.35,
            arousal: 0.45,
            tension: 0.10,
            valence: 0.25,
            fatigue: 0.10,
        };
        let mut buf = Vec::with_capacity(2);
        let dt = 1.0 / 60.0;
        let max_spine_rad = 1.5_f32.to_radians() + 1e-5;
        let max_pel_rad = 1.0_f32.to_radians() + 1e-5;

        let mut samples_at_cycle_boundaries = Vec::new();
        for tick in 0..7200 {
            let s = modulator.step_into(&affect, 0.0, false, dt, &mut buf);
            assert!(s.tempo_scale.is_finite() && (0.94..=1.06).contains(&s.tempo_scale));
            assert!(
                s.breath_depth_scale.is_finite() && (0.85..=1.22).contains(&s.breath_depth_scale)
            );
            assert!(s.spine_sway_rad.iter().all(|v| v.is_finite() && v.abs() <= max_spine_rad));
            assert!(s.pelvis_shift_rad.iter().all(|v| v.is_finite() && v.abs() <= max_pel_rad));
            // Sample every 4.0s (240 ticks) to confirm consecutive 4s loop cycles never repeat identically.
            if tick == 240 || tick == 480 || tick == 720 {
                samples_at_cycle_boundaries.push(s);
            }
        }
        assert!((samples_at_cycle_boundaries[0].spine_sway_rad[0] - samples_at_cycle_boundaries[1].spine_sway_rad[0]).abs() > 1e-4);
        assert!((samples_at_cycle_boundaries[1].tempo_scale - samples_at_cycle_boundaries[2].tempo_scale).abs() > 1e-4);

        // Pelvis lock strictly suppresses pelvis shift and omits SKEL_PELVIS override.
        let locked = modulator.step_into(&affect, 0.85, true, dt, &mut buf);
        assert_eq!(locked.pelvis_shift_rad, [0.0, 0.0]);
        assert!(!buf.iter().any(|o| o.bone_id == SKEL_PELVIS));
    }
}
