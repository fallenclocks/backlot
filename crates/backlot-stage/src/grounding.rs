//! Level 0 Grounding: posture-gated auto `foot_lock` extraction, entity-local moving-platform
//! foot-lock latching (UE 5.4 `FootPlacement` model), dual heel+ball stair probing,
//! critically-damped pelvis drop spring, ankle tilt clamping, hard anti-clip safety pushback,
//! and contour-aligned paired slope placement.

use std::{collections::BTreeMap, sync::Arc};

use backlot_bridge::{
    bones::{
        solve_fk_world_bones_layered, SKEL_HEAD, SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_THIGH,
        SKEL_L_UPPER_ARM, SKEL_PELVIS, SKEL_ROOT, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_THIGH,
        SKEL_R_UPPER_ARM, SKEL_SPINE3,
    },
    ActorSnapshot, ActorStateFlags, ActorTerrainPerception, EntityHandle, LimbSlot,
    SkeletonMetrics, TransformPod, WorldObstacle, WorldPerceptionSnapshot, WorldProbeHit,
    WorldProbeMask, WorldProbeRequest, WorldProbeShape, WorldSnapshot,
};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::{
    bclip::{Bclip, BclipFlags},
    ik::solve_two_bone_ik,
    manifest::{BoneMaskSpec, PostureState},
};

/// Minimum stance duration required before a foot enters locked state (66 ms).
pub const FOOT_LOCK_MIN_STANCE_SEC: f32 = 0.066;
/// Asymmetric smoothing time constant while locking (`alpha -> 1.0`, 40 ms).
pub const FOOT_LOCK_TAU_LOCK_SEC: f32 = 0.040;
/// Asymmetric smoothing time constant while unlocking (`alpha -> 0.0`, 80 ms).
pub const FOOT_LOCK_TAU_UNLOCK_SEC: f32 = 0.080;

/// Schmitt hysteresis lock entry / exit thresholds.
pub const FOOT_LOCK_ENTER_HEIGHT_M: f32 = 0.045;
pub const FOOT_LOCK_EXIT_HEIGHT_M: f32 = 0.085;
pub const FOOT_LOCK_ENTER_VXY_MPS: f32 = 0.22;
pub const FOOT_LOCK_EXIT_VXY_MPS: f32 = 0.55;
pub const FOOT_LOCK_ENTER_VZ_MPS: f32 = 0.35;
pub const FOOT_LOCK_EXIT_VZ_MPS: f32 = 0.45;
/// Persistent ground-plane (zero-lift) contact thresholds for stationary/hip-sway dances & idles.
pub const FOOT_LOCK_GROUND_PLANE_HEIGHT_M: f32 = 0.035;
pub const FOOT_LOCK_GROUND_PLANE_VZ_MPS: f32 = 0.20;
pub const FOOT_LOCK_GROUND_PLANE_MAX_VXY_MPS: f32 = 1.15;
pub const FOOT_LOCK_LIFT_UNLOCK_VZ_MPS: f32 = 0.28;
pub const FOOT_LOCK_GROUND_PLANE_MIN_WINDOW_SEC: f32 = 0.20;
/// Posture eligibility ceiling for foot sole height relative to root (`< 0.12 m`).
pub const FOOT_LOCK_POSTURE_MAX_MIN_FOOT_Z_M: f32 = 0.12;

/// Maximum horizontal drift before a latched foot smoothly slides to prevent leg over-stretch.
pub const FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M: f32 = 0.25;
/// Stair-step elevation jump threshold between heel and ball that decouples tread normal (`8 cm`).
pub const STAIR_STEP_DECOUPLE_DELTA_Z_M: f32 = 0.08;
/// Maximum walkable ground slope before clamping/rejection (`45°`).
pub const MAX_WALKABLE_SLOPE_DEG: f32 = 45.0;
/// Pelvis drop spring natural frequency (`omega_n = 18 rad/s`).
pub const PELVIS_DROP_SPRING_OMEGA_N: f32 = 18.0;
/// Ankle tilt clamps (`35°` pitch / `25°` roll).
pub const MAX_ANKLE_PITCH_DEG: f32 = 35.0;
pub const MAX_ANKLE_ROLL_DEG: f32 = 25.0;
/// Hard anti-clip safety pushback cap (`0.35 m`).
pub const MAX_ANTI_CLIP_PUSHBACK_M: f32 = 0.35;
/// Root snap distance threshold that triggers `SceneCommand::ResetActorCloth` (`0.12 m`).
pub const CLOTH_RESET_ROOT_SNAP_M: f32 = 0.12;
/// Paired slope auto contour-alignment slope threshold (`6°`).
pub const PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG: f32 = 6.0;
/// Maximum per-partner elevation split when paired yaw is fixed (`±10 cm`).
pub const PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M: f32 = 0.10;

/// Default bounded LRU cache size for precomputed `(clip_id_hash, skel_hash)` foot-lock curves.
pub const DEFAULT_FOOT_LOCK_CACHE_CAP: usize = 128;

/// Precomputed posture-gated per-frame foot-lock curve (`alpha_l`, `alpha_r` in `[0, 1]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootLockCurve {
    pub clip_id_hash: u64,
    pub skel_hash: u64,
    pub fps: f32,
    pub duration_sec: f32,
    pub posture_eligible: bool,
    pub alpha_l: Vec<f32>,
    pub alpha_r: Vec<f32>,
}

impl FootLockCurve {
    /// Sample `(alpha_l, alpha_r)` at `time_sec` with linear interpolation.
    pub fn sample(&self, time_sec: f32, looping: bool) -> (f32, f32) {
        if !self.posture_eligible || self.alpha_l.is_empty() || self.alpha_r.is_empty() {
            return (0.0, 0.0);
        }
        let n = self.alpha_l.len().min(self.alpha_r.len());
        if n == 1 || !self.duration_sec.is_finite() || self.duration_sec <= 1e-6 {
            return (self.alpha_l[0], self.alpha_r[0]);
        }
        let t = if time_sec.is_finite() {
            if looping {
                time_sec.rem_euclid(self.duration_sec)
            } else {
                time_sec.clamp(0.0, self.duration_sec)
            }
        } else {
            0.0
        };
        let phase = (t / self.duration_sec).clamp(0.0, 1.0);
        let pos = phase * (n - 1) as f32;
        let i0 = (pos.floor() as usize).min(n - 1);
        let i1 = (i0 + 1).min(n - 1);
        let f = (pos - i0 as f32).clamp(0.0, 1.0);
        let al = (self.alpha_l[i0] + (self.alpha_l[i1] - self.alpha_l[i0]) * f).clamp(0.0, 1.0);
        let ar = (self.alpha_r[i0] + (self.alpha_r[i1] - self.alpha_r[i0]) * f).clamp(0.0, 1.0);
        (al, ar)
    }
}

/// Scale- and spine-count-invariant torso uprightness test for foot-lock eligibility.
///
/// Uses the dimensionless vertical cosine `|Δz| / ‖p_upper - p_pelvis‖ >= 0.45` (angle from
/// vertical <= ~63°) instead of a fixed meter threshold on `SKEL_Spine3`, so 4-spine GTA V,
/// 6-spine RDR2 (where `SKEL_Spine3` is mid-back only ~0.18 m above `SKEL_Pelvis`), GTA VI,
/// and arbitrarily scaled biped rigs all pass when standing/crouching and fail when prone/supine.
pub fn is_torso_upright_for_foot_lock(pelvis: Vec3, upper_torso: Vec3) -> bool {
    if !pelvis.is_finite() || !upper_torso.is_finite() {
        return true;
    }
    let delta = upper_torso - pelvis;
    let len = delta.length();
    if !len.is_finite() || len <= 1e-4 {
        return true;
    }
    (delta.z.abs() / len) >= 0.45
}

/// Scale-invariant kneeling posture detector using dimensionless leg-length ratios:
/// returns `true` when the pelvis sits at kneeling elevation (`<= 0.72 * (upper_leg + lower_leg)`)
/// AND at least one knee (`SKEL_L_Calf` / `SKEL_R_Calf`) rests near the ground
/// (`<= 0.28 * lower_leg`), allowing standing foot-lock to yield cleanly for kneeling roles even
/// when paired with a standing actor inside the same 2-actor scene.
pub fn is_actor_kneeling_geometry(
    pelvis_z_above_ground: f32,
    min_knee_z_above_ground: f32,
    upper_leg_m: f32,
    lower_leg_m: f32,
) -> bool {
    if !pelvis_z_above_ground.is_finite()
        || !min_knee_z_above_ground.is_finite()
        || !upper_leg_m.is_finite()
        || !lower_leg_m.is_finite()
    {
        return false;
    }
    let leg_len = (upper_leg_m + lower_leg_m).max(0.20);
    let low_leg = lower_leg_m.max(0.10);
    pelvis_z_above_ground <= 0.72 * leg_len && min_knee_z_above_ground <= 0.30 * low_leg
}

/// Returns `true` when at least half of a `.bclip`'s sampled frames satisfy scale-invariant
/// kneeling geometry ([`is_actor_kneeling_geometry`]), enabling asymmetric 2-actor scenes
/// (standing initiator + kneeling target) to identify kneeling roles per clip.
pub fn is_bclip_kneeling(bclip: &Bclip, skel: SkeletonMetrics) -> bool {
    let frames = (bclip.header.frame_count as usize).max(1);
    let sample_count = frames.min(16);
    let duration_sec = bclip.duration_sec();
    let looping = bclip.header.flags.contains(BclipFlags::LOOPING);
    let upper_leg_m = (skel.upper_leg_mm as f32 / 1000.0).max(0.15);
    let lower_leg_m = (skel.lower_leg_mm as f32 / 1000.0).max(0.15);
    let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let avg_pelvis_z =
        (SkeletonMetrics::preset_average().pelvis_height_mm as f32 / 1000.0).max(0.001);
    let pelvis_scale = (rest_pelvis_z / avg_pelvis_z).clamp(0.5, 1.8);

    let mut kneeling_samples = 0usize;
    for s in 0..sample_count {
        let t = if sample_count > 1 {
            (s as f32 / (sample_count - 1) as f32) * duration_sec
        } else {
            0.0
        };
        let mut sampled = bclip.sample_with_looping(t, looping);
        for ov in &mut sampled.bone_poses {
            if ov.bone_id == SKEL_PELVIS {
                if let Some(tr) = ov.local_translation {
                    if tr[2].is_finite() && tr[2] < 0.45 && tr[2] > -1.20 {
                        ov.local_translation = Some([
                            tr[0] * pelvis_scale,
                            tr[1] * pelvis_scale,
                            rest_pelvis_z + tr[2] * pelvis_scale,
                        ]);
                    }
                }
            }
        }
        let bones = solve_fk_world_bones_layered(
            TransformPod::IDENTITY,
            skel,
            &[(&sampled.bone_poses, false, 1.0)],
        );
        let find_p = |bid: u16| -> Vec3 {
            bones
                .iter()
                .find_map(|&(id, tf)| (id == bid).then_some(tf.position_vec3()))
                .unwrap_or(Vec3::ZERO)
        };
        let pel = find_p(SKEL_PELVIS);
        let cl = find_p(SKEL_L_CALF);
        let cr = find_p(SKEL_R_CALF);
        if is_actor_kneeling_geometry(pel.z, cl.z.min(cr.z), upper_leg_m, lower_leg_m) {
            kneeling_samples += 1;
        }
    }
    kneeling_samples * 2 >= sample_count
}

/// Posture eligibility helper checking explicit posture hints and geometric foot/spine heights.
pub fn is_posture_foot_lock_eligible(
    posture_hint: Option<PostureState>,
    min_foot_z_rel_root: f32,
    spine_vertical_span_m: Option<f32>,
) -> bool {
    if matches!(
        posture_hint,
        Some(
            PostureState::Seated
                | PostureState::Prone
                | PostureState::Supine
                | PostureState::AllFours
                | PostureState::SideLying
                | PostureState::Elevated
        )
    ) {
        return false;
    }
    if !min_foot_z_rel_root.is_finite() || min_foot_z_rel_root >= FOOT_LOCK_POSTURE_MAX_MIN_FOOT_Z_M
    {
        return false;
    }
    if let Some(span) = spine_vertical_span_m {
        // Horizontal spine (< 0.20 m vertical span from pelvis to Spine3) indicates prone/supine.
        if span.is_finite() && span < 0.20 {
            return false;
        }
    }
    true
}

/// Multi-point surface support plan for non-standing postures keeping the RAGE entity upright
/// while carrying posture elevation and tilt through the pelvis/root bone (`F3` Decision 2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostureSupportPlan {
    pub posture: PostureState,
    /// Target pelvis world Z offset relative to the actor's root Z (`surface_height_m + clearance`).
    pub pelvis_target_z_rel_root_m: f32,
    /// Delta Z to shift the actor's pelvis onto the supporting surface (`>= 0.0` for raised furniture).
    pub surface_pelvis_delta_z_m: f32,
    /// Upright-entity root/pelvis tilt orientation (`[x, y, z, w]` in `z_up_rh`).
    pub root_tilt_quat: [f32; 4],
    /// Canonical bones acting as contact supports against the surface.
    pub support_bones: &'static [u16],
}

/// Compute posture-aware multi-point surface support and upright-entity root-bone tilt for `posture`
/// resting on a surface at `surface_height_m` above ground (`0.0` = floor, `0.45` = bench, `0.55` = bed).
pub fn compute_posture_surface_support(
    posture: PostureState,
    skel: SkeletonMetrics,
    surface_height_m: f32,
) -> PostureSupportPlan {
    use backlot_bridge::bones::{
        SKEL_L_CALF, SKEL_L_FOOT, SKEL_L_HAND, SKEL_PELVIS, SKEL_R_CALF, SKEL_R_FOOT, SKEL_R_HAND,
        SKEL_SPINE2, SKEL_SPINE3,
    };

    let surf_z = if surface_height_m.is_finite() {
        surface_height_m.clamp(0.0, 1.5)
    } else {
        0.0
    };
    let rest_pelvis_z = (skel.pelvis_height_mm as f32 / 1000.0).clamp(0.50, 1.30);
    let half_pi = std::f32::consts::FRAC_PI_2;

    match posture {
        PostureState::Standing | PostureState::Wall => PostureSupportPlan {
            posture,
            pelvis_target_z_rel_root_m: rest_pelvis_z + surf_z,
            surface_pelvis_delta_z_m: surf_z,
            root_tilt_quat: Quat::IDENTITY.to_array(),
            support_bones: &[SKEL_L_FOOT, SKEL_R_FOOT],
        },
        PostureState::Elevated => {
            let elev_z = if surf_z > 0.02 { surf_z } else { 0.45 };
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: rest_pelvis_z + elev_z,
                surface_pelvis_delta_z_m: elev_z,
                root_tilt_quat: Quat::IDENTITY.to_array(),
                support_bones: &[SKEL_L_FOOT, SKEL_R_FOOT],
            }
        }
        PostureState::Kneeling => {
            let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).clamp(0.28, 0.62);
            let thigh_r = (skel.thigh_radius_mm.max(60) as f32 / 1000.0).clamp(0.06, 0.16);
            let clearance = upper_leg + thigh_r;
            let target_z = surf_z + clearance;
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: target_z,
                surface_pelvis_delta_z_m: surf_z,
                root_tilt_quat: Quat::IDENTITY.to_array(),
                support_bones: &[SKEL_L_CALF, SKEL_R_CALF],
            }
        }
        PostureState::Seated => {
            let lower_leg = (skel.lower_leg_mm as f32 / 1000.0).clamp(0.28, 0.60);
            let seat_z = if surf_z > 0.05 { surf_z } else { lower_leg };
            let glute_r = (skel.region_posterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0)
                .clamp(0.08, 0.22);
            let target_z = seat_z + glute_r * 0.5;
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: target_z,
                surface_pelvis_delta_z_m: (target_z - (lower_leg + glute_r * 0.5)).clamp(-0.35, 0.60),
                root_tilt_quat: Quat::IDENTITY.to_array(),
                support_bones: &[SKEL_PELVIS, SKEL_L_FOOT, SKEL_R_FOOT],
            }
        }
        PostureState::Prone => {
            let ant = (skel.region_anterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0)
                .max(skel.region_anterior_mm(Some("SKEL_Spine1")) as f32 / 1000.0)
                .max(skel.region_anterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0)
                .max(0.14)
                + 0.02;
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: surf_z + ant,
                surface_pelvis_delta_z_m: surf_z,
                root_tilt_quat: Quat::from_rotation_x(half_pi - 0.03).to_array(),
                support_bones: &[SKEL_SPINE3, SKEL_PELVIS, SKEL_L_CALF, SKEL_R_CALF],
            }
        }
        PostureState::Supine => {
            let post = (skel.region_posterior_mm(Some("SKEL_Pelvis")) as f32 / 1000.0)
                .max(skel.region_posterior_mm(Some("SKEL_Spine1")) as f32 / 1000.0)
                .max(skel.region_posterior_mm(Some("SKEL_Spine3")) as f32 / 1000.0)
                .max(0.14)
                + 0.02;
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: surf_z + post,
                surface_pelvis_delta_z_m: surf_z,
                root_tilt_quat: Quat::from_rotation_x(-half_pi + 0.03).to_array(),
                support_bones: &[SKEL_SPINE2, SKEL_PELVIS, SKEL_L_FOOT, SKEL_R_FOOT],
            }
        }
        PostureState::AllFours => {
            let upper_leg = (skel.upper_leg_mm as f32 / 1000.0).clamp(0.32, 0.62);
            let thigh_r = (skel.thigh_radius_mm.max(60) as f32 / 1000.0).clamp(0.06, 0.16);
            let clearance = (upper_leg + thigh_r).clamp(0.38, 0.62);
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: surf_z + clearance,
                surface_pelvis_delta_z_m: surf_z,
                root_tilt_quat: Quat::from_rotation_x(half_pi - 0.12).to_array(),
                support_bones: &[SKEL_L_HAND, SKEL_R_HAND, SKEL_L_CALF, SKEL_R_CALF],
            }
        }
        PostureState::SideLying => {
            let hip_half = (skel.hip_width_mm.max(260) as f32 / 2000.0).clamp(0.13, 0.28) + 0.02;
            let q = (Quat::from_rotation_y(half_pi - 0.04) * Quat::from_rotation_x(0.08))
                .normalize();
            PostureSupportPlan {
                posture,
                pelvis_target_z_rel_root_m: surf_z + hip_half,
                surface_pelvis_delta_z_m: surf_z,
                root_tilt_quat: q.to_array(),
                support_bones: &[SKEL_PELVIS, SKEL_SPINE3],
            }
        }
    }
}

/// Apply Schmitt hysteresis + persistent ground-plane (zero-lift) window locking +
/// minimum stance duration (`66 ms`) + asymmetric exponential smoothing
/// (`tau_lock = 40 ms`, `tau_unlock = 80 ms`) to a per-frame foot trajectory.
fn filter_foot_lock_series(
    heights_m: &[f32],
    v_xy_mps: &[f32],
    v_z_mps: &[f32],
    dt: f32,
) -> Vec<f32> {
    let n = heights_m.len();
    if n == 0 || !dt.is_finite() || dt <= 0.0 {
        return vec![0.0; n];
    }

    let min_frames = (FOOT_LOCK_MIN_STANCE_SEC / dt).ceil().max(1.0) as usize;

    // Pass 0: Detect persistent ground-plane contact windows with zero lift phase
    // (characteristic of standing/swaying dances & idles whose un-pinned FK has lateral hip-sway drift).
    let mut ground_plane_window = vec![false; n];
    for i in 0..n {
        let h = heights_m[i];
        let vxy = v_xy_mps[i];
        let vz = v_z_mps[i].abs();
        ground_plane_window[i] = h <= FOOT_LOCK_GROUND_PLANE_HEIGHT_M
            && vz <= FOOT_LOCK_GROUND_PLANE_VZ_MPS
            && vxy <= FOOT_LOCK_GROUND_PLANE_MAX_VXY_MPS;
    }
    let min_gp_frames = (FOOT_LOCK_GROUND_PLANE_MIN_WINDOW_SEC / dt)
        .ceil()
        .max(min_frames as f32) as usize;
    {
        let mut run_start = 0usize;
        while run_start < n {
            if !ground_plane_window[run_start] {
                run_start += 1;
                continue;
            }
            let mut run_end = run_start;
            while run_end < n && ground_plane_window[run_end] {
                run_end += 1;
            }
            let run_len = run_end - run_start;
            if run_len < min_gp_frames && run_len < n {
                for flag in &mut ground_plane_window[run_start..run_end] {
                    *flag = false;
                }
            }
            run_start = run_end;
        }
    }

    // Pass 1: Schmitt hysteresis + persistent ground-plane binary candidate series.
    let mut raw_locked = vec![false; n];
    let mut locked = false;
    let mut locked_via_ground_plane = false;
    for i in 0..n {
        let h = heights_m[i];
        let vxy = v_xy_mps[i];
        let vz = v_z_mps[i].abs();
        if ground_plane_window[i] {
            locked = true;
            locked_via_ground_plane = true;
        } else if !locked {
            if h <= FOOT_LOCK_ENTER_HEIGHT_M
                && vxy <= FOOT_LOCK_ENTER_VXY_MPS
                && vz <= FOOT_LOCK_ENTER_VZ_MPS
            {
                locked = true;
                locked_via_ground_plane = false;
            }
        } else {
            let lift_exit = h >= FOOT_LOCK_ENTER_HEIGHT_M
                || vz >= FOOT_LOCK_LIFT_UNLOCK_VZ_MPS
                || (h >= 0.025 && vxy >= FOOT_LOCK_EXIT_VXY_MPS);
            let standard_exit = h >= FOOT_LOCK_EXIT_HEIGHT_M
                || vxy >= FOOT_LOCK_EXIT_VXY_MPS
                || vz >= FOOT_LOCK_EXIT_VZ_MPS;
            if (locked_via_ground_plane && lift_exit) || standard_exit {
                locked = false;
                locked_via_ground_plane = false;
            }
        }
        raw_locked[i] = locked;
    }

    // Pass 2: Suppress any locked run shorter than `FOOT_LOCK_MIN_STANCE_SEC` (66 ms).
    let mut run_start = 0usize;
    while run_start < n {
        if !raw_locked[run_start] {
            run_start += 1;
            continue;
        }
        let mut run_end = run_start;
        while run_end < n && raw_locked[run_end] {
            run_end += 1;
        }
        if (run_end - run_start) < min_frames {
            for flag in &mut raw_locked[run_start..run_end] {
                *flag = false;
            }
        }
        run_start = run_end;
    }

    // Pass 3: Asymmetric exponential smoothing (`tau_lock = 40 ms`, `tau_unlock = 80 ms`).
    let mut out = vec![0.0f32; n];
    let k_lock = 1.0 - (-dt / FOOT_LOCK_TAU_LOCK_SEC).exp();
    let k_unlock = 1.0 - (-dt / FOOT_LOCK_TAU_UNLOCK_SEC).exp();
    let mut alpha = if raw_locked[0] { 1.0 } else { 0.0 };
    for i in 0..n {
        let target = if raw_locked[i] { 1.0 } else { 0.0 };
        let k = if target > alpha { k_lock } else { k_unlock };
        alpha = (alpha + (target - alpha) * k).clamp(0.0, 1.0);
        out[i] = alpha;
    }
    out
}

/// Extract a posture-gated auto `foot_lock` curve directly from a loaded `.bclip` at load time
/// (zero `.bclip` binary format changes required).
pub fn extract_foot_lock_curve(
    bclip: &Bclip,
    skel: SkeletonMetrics,
    posture_hint: Option<PostureState>,
) -> FootLockCurve {
    let frames = (bclip.header.frame_count as usize).max(1);
    let fps = bclip.header.fps.max(1) as f32;
    let dt = 1.0 / fps;
    let duration_sec = bclip.duration_sec();
    let looping = bclip.header.flags.contains(BclipFlags::LOOPING);
    let heel_m = (skel.heel_offset_mm as f32 / 1000.0).clamp(0.0, 0.25);

    if matches!(
        posture_hint,
        Some(
            PostureState::Seated
                | PostureState::Prone
                | PostureState::Supine
                | PostureState::AllFours
                | PostureState::SideLying
                | PostureState::Elevated
        )
    ) {
        return FootLockCurve {
            clip_id_hash: bclip.header.clip_id_hash,
            skel_hash: skel.hash,
            fps,
            duration_sec,
            posture_eligible: false,
            alpha_l: vec![0.0; frames],
            alpha_r: vec![0.0; frames],
        };
    }

    let mut pos_l = Vec::with_capacity(frames);
    let mut pos_r = Vec::with_capacity(frames);
    let mut h_l = Vec::with_capacity(frames);
    let mut h_r = Vec::with_capacity(frames);
    let mut min_foot_z_rel_root = f32::INFINITY;
    let mut max_spine_span = 0.0f32;
    let mut kneeling_frames = 0usize;
    let mut cum_root_xy = Vec3::ZERO;
    let mut cum_yaw_rad = 0.0f32;
    let upper_leg_m = (skel.upper_leg_mm as f32 / 1000.0).max(0.15);
    let lower_leg_m = (skel.lower_leg_mm as f32 / 1000.0).max(0.15);
    // Match `pose_eval.rs`: rest-relative SKEL_Pelvis translations (`-1.20 < z < 0.45 m`, covering
    // standing sway, kneeling `-0.48 m`, and prone `-0.82 m`) are scaled proportionally to leg
    // length and offset by `rest_pelvis_z`.
    let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
    let avg_pelvis_z =
        (SkeletonMetrics::preset_average().pelvis_height_mm as f32 / 1000.0).max(0.001);
    let pelvis_scale = (rest_pelvis_z / avg_pelvis_z).clamp(0.5, 1.8);

    for f in 0..frames {
        let t = if frames > 1 {
            (f as f32 / (frames - 1) as f32) * duration_sec
        } else {
            0.0
        };
        let mut sampled = bclip.sample_with_looping(t, looping);
        if let Some(rm) = sampled.root_motion_delta {
            if f > 0 {
                let d = Vec3::from_array(rm.delta_m);
                if d.is_finite() {
                    let q_yaw = Quat::from_rotation_z(cum_yaw_rad);
                    cum_root_xy += q_yaw * Vec3::new(d.x, d.y, 0.0);
                }
                if rm.delta_yaw_deg.is_finite() {
                    cum_yaw_rad += rm.delta_yaw_deg.to_radians();
                }
            }
        }

        for ov in &mut sampled.bone_poses {
            if ov.bone_id == SKEL_PELVIS {
                if let Some(t) = ov.local_translation {
                    if t[2].is_finite() && t[2] < 0.45 && t[2] > -1.20 {
                        ov.local_translation = Some([
                            t[0] * pelvis_scale,
                            t[1] * pelvis_scale,
                            rest_pelvis_z + t[2] * pelvis_scale,
                        ]);
                    }
                }
            }
        }

        let root_tf = TransformPod::from_glam(cum_root_xy, Quat::from_rotation_z(cum_yaw_rad));
        let bones = solve_fk_world_bones_layered(root_tf, skel, &[(&sampled.bone_poses, false, 1.0)]);

        let find_p = |bid: u16| -> Vec3 {
            bones
                .iter()
                .find_map(|&(id, tf)| (id == bid).then_some(tf.position_vec3()))
                .unwrap_or(Vec3::ZERO)
        };
        let fl = find_p(SKEL_L_FOOT);
        let fr = find_p(SKEL_R_FOOT);
        let cl = find_p(SKEL_L_CALF);
        let cr = find_p(SKEL_R_CALF);
        let pel = find_p(SKEL_PELVIS);
        let sp3 = find_p(SKEL_SPINE3);

        if is_actor_kneeling_geometry(pel.z, cl.z.min(cr.z), upper_leg_m, lower_leg_m) {
            kneeling_frames += 1;
        }

        let sole_l = (fl.z - heel_m).max(-0.5);
        let sole_r = (fr.z - heel_m).max(-0.5);
        min_foot_z_rel_root = min_foot_z_rel_root.min(sole_l.min(sole_r));
        max_spine_span = max_spine_span.max((sp3.z - pel.z).abs());

        pos_l.push(fl);
        pos_r.push(fr);
        h_l.push(sole_l.max(0.0));
        h_r.push(sole_r.max(0.0));
    }

    let is_kneeling_clip = kneeling_frames * 2 >= frames;
    let posture_eligible = !is_kneeling_clip
        && is_posture_foot_lock_eligible(posture_hint, min_foot_z_rel_root, Some(max_spine_span));
    if !posture_eligible {
        return FootLockCurve {
            clip_id_hash: bclip.header.clip_id_hash,
            skel_hash: skel.hash,
            fps,
            duration_sec,
            posture_eligible: false,
            alpha_l: vec![0.0; frames],
            alpha_r: vec![0.0; frames],
        };
    }

    let compute_vels = |positions: &[Vec3]| -> (Vec<f32>, Vec<f32>) {
        let mut vxy = vec![0.0f32; positions.len()];
        let mut vz = vec![0.0f32; positions.len()];
        for i in 0..positions.len() {
            let delta = if positions.len() <= 1 {
                Vec3::ZERO
            } else if i == 0 {
                (positions[1] - positions[0]) / dt
            } else if i + 1 == positions.len() {
                (positions[i] - positions[i - 1]) / dt
            } else {
                (positions[i + 1] - positions[i - 1]) / (2.0 * dt)
            };
            vxy[i] = delta.x.hypot(delta.y);
            vz[i] = delta.z;
        }
        (vxy, vz)
    };

    let (vxy_l, vz_l) = compute_vels(&pos_l);
    let (vxy_r, vz_r) = compute_vels(&pos_r);

    let alpha_l = filter_foot_lock_series(&h_l, &vxy_l, &vz_l, dt);
    let alpha_r = filter_foot_lock_series(&h_r, &vxy_r, &vz_r, dt);

    FootLockCurve {
        clip_id_hash: bclip.header.clip_id_hash,
        skel_hash: skel.hash,
        fps,
        duration_sec,
        posture_eligible: true,
        alpha_l,
        alpha_r,
    }
}

/// Bounded LRU cache of precomputed [`FootLockCurve`]s keyed by `(clip_id_hash, skel_hash)`.
#[derive(Debug, Clone)]
pub struct FootLockCache {
    entries: BTreeMap<(u64, u64), (u64, Arc<FootLockCurve>)>,
    clock: u64,
    max_entries: usize,
}

impl Default for FootLockCache {
    fn default() -> Self {
        Self::new(DEFAULT_FOOT_LOCK_CACHE_CAP)
    }
}

impl FootLockCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            clock: 0,
            max_entries: max_entries.max(1),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get_or_extract(
        &mut self,
        bclip: &Bclip,
        skel: SkeletonMetrics,
        posture_hint: Option<PostureState>,
    ) -> Arc<FootLockCurve> {
        let key = (bclip.header.clip_id_hash, skel.hash);
        self.clock = self.clock.wrapping_add(1);
        let stamp = self.clock;
        if let Some((used, curve)) = self.entries.get_mut(&key) {
            *used = stamp;
            return Arc::clone(curve);
        }
        let curve = Arc::new(extract_foot_lock_curve(bclip, skel, posture_hint));
        if self.entries.len() >= self.max_entries {
            if let Some(evict) = self
                .entries
                .iter()
                .min_by_key(|(_, (u, _))| *u)
                .map(|(&k, _)| k)
            {
                self.entries.remove(&evict);
            }
        }
        self.entries.insert(key, (stamp, Arc::clone(&curve)));
        curve
    }
}

/// Stateful 1-frame finite-difference live `foot_lock` tracker for native clips (without `.bclip`).
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveFootChannel {
    pub prev_pos: Option<Vec3>,
    pub raw_locked: bool,
    pub stance_accum_sec: f32,
    pub confirmed_locked: bool,
    pub alpha: f32,
}

impl LiveFootChannel {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn step(
        &mut self,
        foot_world: Vec3,
        ground_z: f32,
        heel_m: f32,
        posture_eligible: bool,
        dt: f32,
    ) -> f32 {
        if !foot_world.is_finite() || !dt.is_finite() || dt <= 1e-6 {
            return self.alpha;
        }
        let vel = match self.prev_pos {
            Some(prev) if prev.is_finite() => (foot_world - prev) / dt,
            _ => Vec3::ZERO,
        };
        self.prev_pos = Some(foot_world);

        if !posture_eligible {
            self.raw_locked = false;
            self.confirmed_locked = false;
            self.stance_accum_sec = 0.0;
            let k_unlock = 1.0 - (-dt / FOOT_LOCK_TAU_UNLOCK_SEC).exp();
            self.alpha = (self.alpha * (1.0 - k_unlock)).clamp(0.0, 1.0);
            return self.alpha;
        }

        let h = ((foot_world.z - heel_m) - ground_z).max(0.0);
        let vxy = vel.x.hypot(vel.y);
        let vz = vel.z.abs();

        if !self.raw_locked {
            if h <= FOOT_LOCK_ENTER_HEIGHT_M
                && vxy <= FOOT_LOCK_ENTER_VXY_MPS
                && vz <= FOOT_LOCK_ENTER_VZ_MPS
            {
                self.raw_locked = true;
                self.stance_accum_sec = dt;
            }
        } else if h >= FOOT_LOCK_EXIT_HEIGHT_M
            || vxy >= FOOT_LOCK_EXIT_VXY_MPS
            || vz >= FOOT_LOCK_EXIT_VZ_MPS
        {
            self.raw_locked = false;
            self.confirmed_locked = false;
            self.stance_accum_sec = 0.0;
        } else {
            self.stance_accum_sec += dt;
        }

        if self.raw_locked && self.stance_accum_sec >= FOOT_LOCK_MIN_STANCE_SEC {
            self.confirmed_locked = true;
        }

        let target = if self.confirmed_locked { 1.0 } else { 0.0 };
        let tau = if target > self.alpha {
            FOOT_LOCK_TAU_LOCK_SEC
        } else {
            FOOT_LOCK_TAU_UNLOCK_SEC
        };
        let k = 1.0 - (-dt / tau).exp();
        self.alpha = (self.alpha + (target - self.alpha) * k).clamp(0.0, 1.0);
        self.alpha
    }
}

/// Dual heel+ball stair-safe probe result for a single foot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedFootGround {
    pub contact_z: f32,
    pub normal: Vec3,
    pub is_stair_step: bool,
    pub hit_entity: Option<EntityHandle>,
    pub entity_transform: Option<TransformPod>,
    pub material_hash: u32,
}

/// Construct the 4 dual heel+ball downward [`WorldProbeRequest`]s (`[L_heel, L_ball, R_heel, R_ball]`)
/// with `WorldProbeMask::GROUND_DEFAULT` (`19`).
pub fn build_foot_ground_probes(
    actor: &ActorSnapshot,
    bones: &[(u16, TransformPod)],
    ignore: &[EntityHandle],
) -> [WorldProbeRequest; 4] {
    let root_pos = actor.root.position_vec3();
    let root_rot = actor.root.rotation_quat();

    let foot_tf = |bid: u16, x_sign: f32| -> (Vec3, Quat) {
        if let Some(tf) = bones.iter().find_map(|&(id, tf)| (id == bid).then_some(tf)) {
            let p = tf.position_vec3();
            if p.is_finite() {
                return (p, tf.rotation_quat());
            }
        }
        let heel = actor.skeleton.heel_offset_mm as f32 / 1000.0;
        (root_pos + root_rot * Vec3::new(x_sign * 0.10, 0.0, heel), root_rot)
    };

    let (lf_pos, lf_rot) = foot_tf(SKEL_L_FOOT, 1.0);
    let (rf_pos, rf_rot) = foot_tf(SKEL_R_FOOT, -1.0);

    let make_ray = |base: Vec3, rot: Quat, local_y: f32| -> WorldProbeRequest {
        let p = base + rot * Vec3::new(0.0, local_y, 0.0);
        WorldProbeRequest {
            start: [p.x, p.y, p.z + 0.55],
            end: [p.x, p.y, p.z - 0.65],
            shape: WorldProbeShape::Ray,
            mask: WorldProbeMask::GROUND_DEFAULT,
            ignore: ignore.to_vec(),
        }
    };

    [
        make_ray(lf_pos, lf_rot, 0.02),   // Left heel
        make_ray(lf_pos, lf_rot, -0.15),  // Left ball
        make_ray(rf_pos, rf_rot, 0.02),   // Right heel
        make_ray(rf_pos, rf_rot, -0.15),  // Right ball
    ]
}

fn sanitize_ground_normal(raw: [f32; 3]) -> Vec3 {
    let v = Vec3::from_array(raw);
    if v.is_finite() && v.length_squared() > 1e-8 {
        let n = v.normalize();
        if n.z < 0.0 { -n } else { n }
    } else {
        Vec3::Z
    }
}

fn slope_deg(n: Vec3) -> f32 {
    n.z.clamp(-1.0, 1.0).acos().to_degrees()
}

/// Resolve dual heel + ball probes into stair-safe contact height and decoupled surface normal.
///
/// - Height uses `max(z_heel, z_ball)` so the foot rests cleanly on the higher stair tread.
/// - Whenever `|z_heel - z_ball| > 0.08 m`, orientation normal is clamped to horizontal `(0, 0, 1)`
///   so stair noses / risers NEVER fail the `45°` walkable slope filter!
pub fn resolve_dual_foot_probe(
    heel_hit: Option<WorldProbeHit>,
    ball_hit: Option<WorldProbeHit>,
    max_slope_deg: f32,
) -> Option<ResolvedFootGround> {
    let max_slope = if max_slope_deg.is_finite() {
        max_slope_deg.clamp(5.0, 60.0)
    } else {
        MAX_WALKABLE_SLOPE_DEG
    };

    match (heel_hit, ball_hit) {
        (None, None) => None,
        (Some(h), None) | (None, Some(h)) => {
            let n = sanitize_ground_normal(h.normal);
            let s = slope_deg(n);
            let final_n = if s <= max_slope { n } else { Vec3::Z };
            Some(ResolvedFootGround {
                contact_z: h.position[2],
                normal: final_n,
                is_stair_step: false,
                hit_entity: h.hit_entity,
                entity_transform: h.entity_transform,
                material_hash: h.material_hash,
            })
        }
        (Some(heel), Some(ball)) => {
            let zh = heel.position[2];
            let zb = ball.position[2];
            let dz = (zh - zb).abs();
            let top = if zb >= zh { ball } else { heel };
            let is_stair_step = dz > STAIR_STEP_DECOUPLE_DELTA_Z_M;

            let nh = sanitize_ground_normal(heel.normal);
            let nb = sanitize_ground_normal(ball.normal);
            let nh_ok = slope_deg(nh) <= max_slope;
            let nb_ok = slope_deg(nb) <= max_slope;
            let slope_normal = match (nh_ok, nb_ok) {
                (true, true) => (nh + nb).normalize_or(Vec3::Z),
                (true, false) => nh,
                (false, true) => nb,
                (false, false) => Vec3::Z,
            };
            // Smoothly blend toward horizontal stair tread normal across `dz in [0.04, 0.10] m`
            // so stair noses do not induce a sudden cliff jump in ankle orientation.
            let stair_u = ((dz - 0.04) / 0.06).clamp(0.0, 1.0);
            let stair_s = stair_u * stair_u * (3.0 - 2.0 * stair_u);
            let normal = slope_normal.lerp(Vec3::Z, stair_s).normalize_or(Vec3::Z);

            Some(ResolvedFootGround {
                contact_z: zh.max(zb),
                normal,
                is_stair_step,
                hit_entity: top.hit_entity,
                entity_transform: top.entity_transform,
                material_hash: top.material_hash,
            })
        }
    }
}

/// Entity-local moving-platform foot-lock latch (UE 5.4 `FootPlacement` model).
///
/// Stores planted coordinates in `hit_entity` local space (`T_hit^-1 * foot_world`) and
/// reconstructs world coordinates via `T_hit_now * local_plant`, guaranteeing `0.000 m`
/// sliding on moving trains, wagons, boats, and elevators.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FootPlantLatch {
    pub latched: bool,
    pub hit_entity: Option<EntityHandle>,
    pub local_plant: Vec3,
    pub local_normal: Vec3,
}

impl FootPlantLatch {
    pub fn release(&mut self) {
        self.latched = false;
        self.hit_entity = None;
    }

    /// Look up the current world transform for `entity` from either a probe hit or `world`.
    pub fn resolve_entity_transform(
        entity: EntityHandle,
        probe_tf: Option<TransformPod>,
        world: Option<&WorldSnapshot>,
    ) -> Option<TransformPod> {
        if let Some(tf) = probe_tf {
            return Some(tf);
        }
        let w = world?;
        if let Some(v) = w.vehicles.iter().find(|v| v.handle == entity) {
            return Some(v.root);
        }
        if let Some(a) = w.actors.iter().find(|a| a.handle == entity) {
            return Some(a.root);
        }
        None
    }

    /// Update the latch for the current frame and return the reconstructed world-space
    /// planted target `(world_pos, world_normal)`.
    pub fn update(
        &mut self,
        animated_foot_world: Vec3,
        ground: Option<ResolvedFootGround>,
        alpha: f32,
        world: Option<&WorldSnapshot>,
    ) -> (Vec3, Vec3) {
        let ground_normal = ground.map_or(Vec3::Z, |g| g.normal);
        let safe_anim = if animated_foot_world.is_finite() {
            animated_foot_world
        } else {
            Vec3::ZERO
        };

        if alpha < 0.05 {
            self.release();
            return (safe_anim, ground_normal);
        }

        let has_probe = ground.is_some();
        let probe_entity = ground.and_then(|g| g.hit_entity);
        let probe_tf = ground.and_then(|g| g.entity_transform);

        // Engage or re-latch if unlocked or if a live probe reports a changed supporting entity.
        // When `ground` is temporarily `None` on a frame, preserve the existing latch continuity.
        if !self.latched || (has_probe && self.hit_entity != probe_entity) {
            self.latched = true;
            self.hit_entity = probe_entity;
            if let Some(ent) = probe_entity {
                if let Some(tf) = Self::resolve_entity_transform(ent, probe_tf, world) {
                    let inv_rot = tf.rotation_quat().inverse();
                    self.local_plant = inv_rot * (safe_anim - tf.position_vec3());
                    self.local_normal = (inv_rot * ground_normal).normalize_or(Vec3::Z);
                } else {
                    self.local_plant = safe_anim;
                    self.local_normal = ground_normal;
                }
            } else {
                self.local_plant = safe_anim;
                self.local_normal = ground_normal;
            }
        }

        // Reconstruct world-space plant via current entity transform `T_hit_now * local_plant`.
        let (mut plant_world, plant_normal) = if let Some(ent) = self.hit_entity {
            if let Some(tf) = Self::resolve_entity_transform(ent, probe_tf, world) {
                let rot = tf.rotation_quat();
                (
                    tf.position_vec3() + rot * self.local_plant,
                    (rot * self.local_normal).normalize_or(Vec3::Z),
                )
            } else {
                (self.local_plant, self.local_normal)
            }
        } else {
            (self.local_plant, self.local_normal)
        };

        // Clamp horizontal drift to `FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M` (0.25 m) so a moving
        // animation clip doesn't over-stretch the leg while staying exact when within bounds.
        let horiz_delta = Vec3::new(
            plant_world.x - safe_anim.x,
            plant_world.y - safe_anim.y,
            0.0,
        );
        let horiz_len = horiz_delta.length();
        if horiz_len > FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M {
            let clamped = safe_anim + horiz_delta * (FOOT_LATCH_MAX_HORIZONTAL_DRIFT_M / horiz_len);
            plant_world.x = clamped.x;
            plant_world.y = clamped.y;
            // Slide local plant smoothly to match clamped position.
            if let Some(ent) = self.hit_entity {
                if let Some(tf) = Self::resolve_entity_transform(ent, probe_tf, world) {
                    let inv_rot = tf.rotation_quat().inverse();
                    self.local_plant = inv_rot * (plant_world - tf.position_vec3());
                }
            } else {
                self.local_plant = plant_world;
            }
        }

        // Blend smoothly between animated foot and latched world target by `alpha`.
        let blended = safe_anim.lerp(plant_world, alpha.clamp(0.0, 1.0));
        (blended, plant_normal)
    }
}

/// Critically-damped second-order spring (`omega_n = 18 rad/s`) smoothing pelvis elevation drops.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PelvisDropSpring {
    pub offset_z: f32,
    pub vel_z: f32,
}

impl PelvisDropSpring {
    pub fn reset(&mut self) {
        self.offset_z = 0.0;
        self.vel_z = 0.0;
    }

    /// Advance critically-damped pelvis drop spring (`omega_n = 18 rad/s`, `zeta = 1.0`) by `dt`.
    pub fn step(&mut self, target_offset_z: f32, dt: f32) -> f32 {
        let target = if target_offset_z.is_finite() {
            target_offset_z
        } else {
            0.0
        };
        if !dt.is_finite() || dt <= 1e-6 {
            return self.offset_z;
        }
        // Implicit Euler with critical damping (zeta = 1.0, omega_n = 18 rad/s): unconditionally stable.
        let w = PELVIS_DROP_SPRING_OMEGA_N;
        let denom = 1.0 + 2.0 * w * dt + w * w * dt * dt;
        let v_next = (self.vel_z + dt * w * w * (target - self.offset_z)) / denom;
        let x_next = self.offset_z + dt * v_next;
        if x_next.is_finite() && v_next.is_finite() {
            self.offset_z = x_next;
            self.vel_z = v_next;
        } else {
            self.reset();
        }
        self.offset_z
    }
}

/// Align foot rotation to `ground_normal` while strictly clamping local pitch to `±35°`
/// and local roll to `±25°` (preventing broken ankles on slopes/curbs).
pub fn clamp_ankle_tilt_quat(foot_rot: Quat, ground_normal: Vec3) -> Quat {
    let base = if foot_rot.is_finite() && foot_rot.length_squared() > 1e-8 {
        foot_rot.normalize()
    } else {
        Quat::IDENTITY
    };
    let n = if ground_normal.is_finite() && ground_normal.length_squared() > 1e-8 {
        ground_normal.normalize()
    } else {
        Vec3::Z
    };
    let local_n = (base.inverse() * n).normalize_or(Vec3::Z);
    // Align local +Z to `local_n`, then clamp local XYZ pitch (X) and roll (Y) strictly.
    let align_local = Quat::from_rotation_arc(Vec3::Z, local_n);
    let (pitch, roll, _yaw) = align_local.to_euler(EulerRot::XYZ);
    let max_pitch = MAX_ANKLE_PITCH_DEG.to_radians();
    let max_roll = MAX_ANKLE_ROLL_DEG.to_radians();
    let clamped_local = Quat::from_euler(
        EulerRot::XYZ,
        pitch.clamp(-max_pitch, max_pitch),
        roll.clamp(-max_roll, max_roll),
        0.0,
    );
    (base * clamped_local).normalize()
}

/// Hard anti-clip safety pushback: strictly active ONLY when `d_pen > 0`, capped at `0.35 m`,
/// returning exact `0.0` when `d_pen <= 0` (zero force when not penetrating!).
pub fn compute_anti_clip_pushback_m(foot_z: f32, surface_z: f32, heel_offset_m: f32) -> f32 {
    if !foot_z.is_finite() || !surface_z.is_finite() || !heel_offset_m.is_finite() {
        return 0.0;
    }
    let d_pen = (surface_z + heel_offset_m.max(0.0)) - foot_z;
    if d_pen > 0.0 {
        d_pen.min(MAX_ANTI_CLIP_PUSHBACK_M)
    } else {
        0.0
    }
}

/// Determine whether native RAGE leg IK should be disabled based on active clip bone masks.
///
/// Keeps native leg IK **enabled** (`false`) when all active masks are upper-body-only, and
/// disables native leg IK (`true`) whenever Backlot owns full-body (`SKEL_ROOT` / `SKEL_Pelvis`)
/// or lower-body leg bones (`Thigh` / `Calf` / `Foot`).
pub fn should_disable_native_leg_ik(masks: &[Option<&BoneMaskSpec>], has_foot_pins: bool) -> bool {
    if has_foot_pins {
        return true;
    }
    for mask_opt in masks {
        let Some(mask) = mask_opt else {
            // Unmasked full-body clip.
            return true;
        };
        for bone in &mask.bones {
            if matches!(
                bone.as_str(),
                "SKEL_ROOT"
                    | "SKEL_Pelvis"
                    | "SKEL_L_Thigh"
                    | "SKEL_L_Calf"
                    | "SKEL_L_Foot"
                    | "SKEL_R_Thigh"
                    | "SKEL_R_Calf"
                    | "SKEL_R_Foot"
            ) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` whenever an actor's root transform snapped by `> 0.12 m` in a single tick,
/// signaling that `SceneCommand::ResetActorCloth` should be emitted.
pub fn root_snap_needs_cloth_reset(prev_root: Option<Vec3>, current_root: Vec3) -> bool {
    let Some(prev) = prev_root else {
        return false;
    };
    if !prev.is_finite() || !current_root.is_finite() {
        return false;
    }
    prev.distance_squared(current_root) > CLOTH_RESET_ROOT_SNAP_M * CLOTH_RESET_ROOT_SNAP_M
}

/// Output of Level 0 grounding for a single actor on one simulation tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundingSolution {
    pub pelvis_delta_world: [f32; 3],
    pub left_foot_target: Option<([f32; 3], [f32; 3], f32)>,
    pub left_ankle_rot: Option<[f32; 4]>,
    pub right_foot_target: Option<([f32; 3], [f32; 3], f32)>,
    pub right_ankle_rot: Option<[f32; 4]>,
    pub alpha_l: f32,
    pub alpha_r: f32,
    pub left_anti_clip_pushback_m: f32,
    pub right_anti_clip_pushback_m: f32,
    /// `(target_world, pole_world)` for each foot regardless of weight: the latched plant while
    /// latched, otherwise the animated (pre-IK) foot with the anti-clip floor applied. Lets the
    /// caller hold a planted foot against hip motion while the foot-lock curve is still gated.
    pub left_foot_hold: ([f32; 3], [f32; 3]),
    pub right_foot_hold: ([f32; 3], [f32; 3]),
    /// Smoothed `[0, 1]` posture foot-lock eligibility applied to this tick's alphas.
    pub posture_foot_lock_eligibility: f32,
}

/// Stateful anti-clip hold/release filter preventing 1-frame post-IK readback bang-bang
/// oscillation (`weight: 1.0 <-> 0.0` at Nyquist frequency) when a foot is unlocked (`alpha <= 0.05`)
/// while its raw animated ankle dips below `ground_z + heel_m`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AntiClipHoldState {
    pub weight: f32,
    pub floor_z: f32,
    pub hold_remaining_sec: f32,
}

impl AntiClipHoldState {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Update anti-clip hold state and return `(clamped_target_z, anti_clip_weight)`.
    pub fn step(
        &mut self,
        foot_z: f32,
        floor_z: f32,
        push_m: f32,
        alpha: f32,
        clear_margin_m: f32,
        dt: f32,
    ) -> (f32, f32) {
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        if push_m > 0.0 && foot_z.is_finite() && floor_z.is_finite() {
            self.floor_z = floor_z;
            self.hold_remaining_sec = FOOT_LOCK_MIN_STANCE_SEC;
            self.weight = 1.0;
            return (foot_z + push_m, 1.0);
        }
        if self.weight <= 1e-4 {
            self.weight = 0.0;
            self.hold_remaining_sec = 0.0;
            return (foot_z, 0.0);
        }
        if alpha > 0.05 {
            // Regular foot-lock curve already controls the foot cleanly — decay hold smoothly.
            let k_unlock = if safe_dt > 0.0 {
                1.0 - (-safe_dt / FOOT_LOCK_TAU_UNLOCK_SEC).exp()
            } else {
                0.0
            };
            self.weight = (self.weight * (1.0 - k_unlock)).clamp(0.0, 1.0);
            if self.weight <= 0.02 {
                self.reset();
            }
            return (foot_z, self.weight);
        }
        // Keep `floor_z` fresh against terrain changes while holding.
        if floor_z.is_finite() {
            self.floor_z = floor_z;
        }
        let near_floor = foot_z.is_finite() && foot_z <= self.floor_z + clear_margin_m.max(0.0);
        if near_floor && self.hold_remaining_sec > 0.0 {
            self.hold_remaining_sec = (self.hold_remaining_sec - safe_dt).max(0.0);
            return (foot_z.max(self.floor_z), self.weight);
        }
        // Smooth exponential release (`tau = 80 ms`) so unlocked feet never snap 1.0 -> 0.0.
        let k_unlock = if safe_dt > 0.0 {
            1.0 - (-safe_dt / FOOT_LOCK_TAU_UNLOCK_SEC).exp()
        } else {
            0.0
        };
        self.weight = (self.weight * (1.0 - k_unlock)).clamp(0.0, 1.0);
        if self.weight <= 0.02 {
            self.reset();
            return (foot_z, 0.0);
        }
        (foot_z.max(self.floor_z), self.weight)
    }
}

/// Per-actor stateful Level 0 grounding solver (zero per-tick heap allocations).
#[derive(Debug, Clone, Default)]
pub struct ActorGroundingState {
    pub live_l: LiveFootChannel,
    pub live_r: LiveFootChannel,
    pub latch_l: FootPlantLatch,
    pub latch_r: FootPlantLatch,
    pub anti_clip_l: AntiClipHoldState,
    pub anti_clip_r: AntiClipHoldState,
    pub pelvis_spring: PelvisDropSpring,
    pub prev_root_pos: Option<Vec3>,
    /// Set to `true` once the active node's clip `blend_in_sec` latch ramp completes so looping
    /// nodes (`elapsed_sec` wrapping back to `0.0`) never unlatch on loop boundaries.
    pub blend_in_completed: bool,
    /// Schmitt hysteresis latch preventing 1-frame kneeling flip-flop near pelvis/knee height thresholds.
    pub kneeling_latched: bool,
    /// Exponentially smoothed `[0, 1]` posture eligibility blend preventing sudden leg lock/unlock snaps.
    pub posture_foot_lock_blend: Option<f32>,
}

impl ActorGroundingState {
    pub fn reset(&mut self) {
        self.live_l.reset();
        self.live_r.reset();
        self.latch_l.release();
        self.latch_r.release();
        self.anti_clip_l.reset();
        self.anti_clip_r.reset();
        self.pelvis_spring.reset();
        self.prev_root_pos = None;
        self.blend_in_completed = false;
        self.kneeling_latched = false;
        self.posture_foot_lock_blend = None;
    }

    /// Solve Level 0 grounding for `actor` given optional precomputed `curve_alphas`
    /// (from `.bclip` [`FootLockCurve`]) and dual heel+ball `foot_probes` (`[L_heel, L_ball, R_heel, R_ball]`).
    #[allow(clippy::too_many_arguments)]
    pub fn solve(
        &mut self,
        actor: &ActorSnapshot,
        bones: &[(u16, TransformPod)],
        posture: PostureState,
        curve_alphas: Option<(f32, f32)>,
        foot_probes: Option<&[Option<WorldProbeHit>; 4]>,
        world: Option<&WorldSnapshot>,
        dt: f32,
    ) -> GroundingSolution {
        self.solve_with_foot_rotations(
            actor, bones, posture, curve_alphas, foot_probes, world, dt, [None; 2],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn solve_with_foot_rotations(
        &mut self,
        actor: &ActorSnapshot,
        bones: &[(u16, TransformPod)],
        posture: PostureState,
        curve_alphas: Option<(f32, f32)>,
        foot_probes: Option<&[Option<WorldProbeHit>; 4]>,
        world: Option<&WorldSnapshot>,
        dt: f32,
        feet_world: [Option<Quat>; 2],
    ) -> GroundingSolution {
        let root_pos = actor.root.position_vec3();
        let root_rot = actor.root.rotation_quat();
        let heel_m = (actor.skeleton.heel_offset_mm as f32 / 1000.0).clamp(0.0, 0.25);

        // If the actor root snapped/teleported on static ground (not riding a moving platform),
        // release stale foot latches so feet never yank backward toward pre-snap coordinates.
        if let Some(prev_root) = self.prev_root_pos {
            if prev_root.is_finite()
                && root_pos.is_finite()
                && prev_root.distance(root_pos) > 0.08
            {
                if self.latch_l.hit_entity.is_none() {
                    self.latch_l.release();
                    self.live_l.reset();
                }
                if self.latch_r.hit_entity.is_none() {
                    self.latch_r.release();
                    self.live_r.reset();
                }
            }
        }
        self.prev_root_pos = root_pos.is_finite().then_some(root_pos);

        // Explicit bone provenance fast path: when the bridge flags live engine world-space bone
        // matrices (`BONES_LIVE_WORLD_SPACE`), bones are already in current world space — never
        // re-anchor them regardless of skeleton height, crouch posture, or hip sway.
        //
        // Otherwise (legacy/synthetic snapshots without explicit provenance), apply a single
        // scale-invariant check anchored to `pelvis_h`: only re-anchor ground-level, Z-up
        // `SKEL_ROOT` snapshots that are genuinely offset from `actor.root`.
        let bone_reanchor: Option<(Vec3, Quat)> = if actor
            .flags
            .contains(ActorStateFlags::BONES_LIVE_WORLD_SPACE)
        {
            None
        } else {
            let pelvis_h = (actor.skeleton.pelvis_height_mm as f32 / 1000.0).max(0.10);
            bones
                .iter()
                .find_map(|&(id, tf)| (id == SKEL_ROOT).then_some(tf))
                .and_then(|b_root| {
                    let bp = b_root.position_vec3();
                    let bq = b_root.rotation_quat();
                    if !bp.is_finite() || !bq.is_finite() {
                        return None;
                    }
                    if (bp.z - root_pos.z).abs() > 0.30 * pelvis_h {
                        return None;
                    }
                    if (bq * Vec3::Z).dot(root_rot * Vec3::Z) < 0.90 {
                        return None;
                    }
                    let pos_moved = bp.distance_squared(root_pos) > 1e-4;
                    let rot_moved = bq.angle_between(root_rot) > 0.01;
                    if !pos_moved && !rot_moved {
                        return None;
                    }
                    let rel_q = (root_rot * bq.inverse()).normalize();
                    if rot_moved {
                        let foot_span_thresh = 0.05 * pelvis_h;
                        let raw_lf = bones
                            .iter()
                            .find_map(|&(id, tf)| (id == SKEL_L_FOOT).then_some(tf.position_vec3()))
                            .filter(|p| p.is_finite());
                        let raw_rf = bones
                            .iter()
                            .find_map(|&(id, tf)| (id == SKEL_R_FOOT).then_some(tf.position_vec3()))
                            .filter(|p| p.is_finite());
                        if let (Some(lf), Some(rf)) = (raw_lf, raw_rf) {
                            let lr = lf - rf;
                            if lr.truncate().length() > foot_span_thresh {
                                let root_x = root_rot * Vec3::X;
                                let raw_lr_dot = lr.dot(root_x);
                                let new_lr_dot = (rel_q * lr).dot(root_x);
                                if raw_lr_dot > foot_span_thresh && new_lr_dot < 0.0 {
                                    return None;
                                }
                            }
                        }
                    }
                    Some((bp, rel_q))
                })
        };

        let find_tf = |bid: u16| -> Option<TransformPod> {
            bones
                .iter()
                .find_map(|&(id, tf)| (id == bid).then_some(tf))
                .map(|tf| {
                    if let Some((bp, rel_q)) = bone_reanchor {
                        let p = root_pos + rel_q * (tf.position_vec3() - bp);
                        let q = (rel_q * tf.rotation_quat()).normalize();
                        TransformPod::from_glam(p, q)
                    } else {
                        tf
                    }
                })
        };

        let lf_tf = find_tf(SKEL_L_FOOT).unwrap_or_else(|| {
            TransformPod::from_glam(root_pos + root_rot * Vec3::new(0.10, 0.0, heel_m), root_rot)
        });
        let rf_tf = find_tf(SKEL_R_FOOT).unwrap_or_else(|| {
            TransformPod::from_glam(root_pos + root_rot * Vec3::new(-0.10, 0.0, heel_m), root_rot)
        });
        let lf_pos = lf_tf.position_vec3();
        let rf_pos = rf_tf.position_vec3();

        let probe_ground_l =
            foot_probes.and_then(|p| resolve_dual_foot_probe(p[0], p[1], MAX_WALKABLE_SLOPE_DEG));
        let probe_ground_r =
            foot_probes.and_then(|p| resolve_dual_foot_probe(p[2], p[3], MAX_WALKABLE_SLOPE_DEG));
        let fallback_normal = sanitize_ground_normal(actor.ground_normal);
        let ground_l = probe_ground_l.unwrap_or(ResolvedFootGround {
            contact_z: root_pos.z,
            normal: fallback_normal,
            is_stair_step: false,
            hit_entity: None,
            entity_transform: None,
            material_hash: 0,
        });
        let ground_r = probe_ground_r.unwrap_or(ResolvedFootGround {
            contact_z: root_pos.z,
            normal: fallback_normal,
            is_stair_step: false,
            hit_entity: None,
            entity_transform: None,
            material_hash: 0,
        });

        // Scale- & spine-count-invariant torso uprightness: pick the highest available upper-torso
        // bone (`SKEL_Head` -> shoulder midpoint -> `SKEL_Spine3`) and test dimensionless vertical
        // cosine `|Δz| / ‖Δp‖ >= 0.45`, so 6-spine RDR2 rigs (where `SKEL_Spine3` is mid-back only
        // ~0.18 m above `SKEL_Pelvis`) never falsely fail foot-lock eligibility when standing.
        let upper_torso_pos = find_tf(SKEL_HEAD)
            .map(|tf| tf.position_vec3())
            .filter(|p| p.is_finite())
            .or_else(|| match (find_tf(SKEL_L_UPPER_ARM), find_tf(SKEL_R_UPPER_ARM)) {
                (Some(l), Some(r)) => {
                    let mid = 0.5 * (l.position_vec3() + r.position_vec3());
                    mid.is_finite().then_some(mid)
                }
                _ => None,
            })
            .or_else(|| {
                find_tf(SKEL_SPINE3)
                    .map(|tf| tf.position_vec3())
                    .filter(|p| p.is_finite())
            });
        let spine_span = match (find_tf(SKEL_PELVIS), upper_torso_pos) {
            (Some(p), Some(u)) => {
                if is_torso_upright_for_foot_lock(p.position_vec3(), u) {
                    None
                } else {
                    Some(0.0)
                }
            }
            _ => None,
        };
        // Leg-length geometry shared across kneeling detection, anti-clip clearance, pelvis drop
        // spring, and knee pole.
        let upper_leg = (actor.skeleton.upper_leg_mm as f32 / 1000.0).max(0.15);
        let lower_leg = (actor.skeleton.lower_leg_mm as f32 / 1000.0).max(0.15);
        let clear_margin_m = (0.02 * lower_leg).clamp(0.004, 0.02);

        // Scale-invariant kneeling detection: when knees rest near ground with lowered pelvis
        // (or explicit `PostureState::Kneeling`), yield standing flat-boot foot-lock so folded-back
        // kneeling shins/ankles are never twisted upright, while still keeping gentle anti-clip
        // floor protection at horizontal ankle clearance (`~0.10 * lower_leg`).
        let ground_ref_z = ground_l.contact_z.min(ground_r.contact_z);
        let pelvis_above_ground = find_tf(SKEL_PELVIS)
            .map(|tf| tf.position_vec3().z - ground_ref_z)
            .filter(|v| v.is_finite());
        let min_knee_above_ground = match (find_tf(SKEL_L_CALF), find_tf(SKEL_R_CALF)) {
            (Some(l), Some(r)) => Some(l.position_vec3().z.min(r.position_vec3().z) - ground_ref_z),
            (Some(k), None) | (None, Some(k)) => Some(k.position_vec3().z - ground_ref_z),
            (None, None) => None,
        }
        .filter(|v| v.is_finite());
        let leg_len = (upper_leg + lower_leg).max(0.20);
        let low_leg = lower_leg.max(0.10);
        if posture == PostureState::Kneeling {
            self.kneeling_latched = true;
        } else if let (Some(pz), Some(kz)) = (pelvis_above_ground, min_knee_above_ground) {
            if !self.kneeling_latched {
                if pz <= 0.72 * leg_len && kz <= 0.30 * low_leg {
                    self.kneeling_latched = true;
                }
            } else if pz >= 0.80 * leg_len || kz >= 0.42 * low_leg {
                self.kneeling_latched = false;
            }
        } else {
            self.kneeling_latched = false;
        }
        let is_kneeling = posture == PostureState::Kneeling || self.kneeling_latched;

        let min_foot_rel = ((lf_pos.z - heel_m) - root_pos.z)
            .min((rf_pos.z - heel_m) - root_pos.z)
            .min((lf_pos.z - heel_m) - ground_l.contact_z)
            .min((rf_pos.z - heel_m) - ground_r.contact_z);
        let raw_posture_eligible = !is_kneeling
            && is_posture_foot_lock_eligible(Some(posture), min_foot_rel, spine_span);
        let target_elig = if raw_posture_eligible { 1.0_f32 } else { 0.0_f32 };
        let elig_blend = match self.posture_foot_lock_blend {
            Some(prev) if dt.is_finite() && dt > 1e-6 => {
                let alpha = 1.0 - (-dt / 0.10).exp();
                (prev + (target_elig - prev) * alpha).clamp(0.0, 1.0)
            }
            _ => target_elig,
        };
        self.posture_foot_lock_blend = Some(elig_blend);
        let posture_eligible = elig_blend >= 0.5;

        let (alpha_l, alpha_r) = match curve_alphas {
            Some((al, ar)) => (
                (al.clamp(0.0, 1.0) * elig_blend).clamp(0.0, 1.0),
                (ar.clamp(0.0, 1.0) * elig_blend).clamp(0.0, 1.0),
            ),
            None => (
                self.live_l
                    .step(lf_pos, ground_l.contact_z, heel_m, posture_eligible, dt)
                    * elig_blend,
                self.live_r
                    .step(rf_pos, ground_r.contact_z, heel_m, posture_eligible, dt)
                    * elig_blend,
            ),
        };

        let (mut target_l, latch_norm_l) =
            self.latch_l.update(lf_pos, probe_ground_l, alpha_l, world);
        let (mut target_r, latch_norm_r) =
            self.latch_r.update(rf_pos, probe_ground_r, alpha_r, world);
        let norm_l = if probe_ground_l.is_some() {
            latch_norm_l
        } else {
            ground_l.normal
        };
        let norm_r = if probe_ground_r.is_some() {
            latch_norm_r
        } else {
            ground_r.normal
        };

        // Apply ground height projection weighted by `alpha`, plus stateful anti-clip pushback
        // (prevents 1-frame post-IK readback Nyquist knee oscillation when unlocked).
        // For kneeling actors whose shins lie flat behind their knees, use horizontal ankle
        // clearance (`0.10 * lower_leg`) rather than upright boot heel elevation.
        let clearance = |rotation: Option<Quat>, normal: Vec3| {
            if is_kneeling {
                return (0.10 * lower_leg).min(heel_m);
            }
            let Some(q) = rotation.filter(|q| q.is_normalized()) else {
                return heel_m;
            };
            // Lift vertically at fixed latch XY until both capsule end spheres
            // clear the contact plane. Preserve any larger authored boot offset.
            let n = if normal.z >= MAX_WALKABLE_SLOPE_DEG.to_radians().cos() {
                normal
            } else {
                Vec3::Z
            };
            let foot = crate::body_proxy::foot_capsule(Vec3::ZERO, q, heel_m);
            let low = n.dot(Vec3::from_array(foot.start)).min(n.dot(Vec3::from_array(foot.end)));
            heel_m.max((foot.radius - low) / n.z)
        };
        let clearance_l = clearance(feet_world[0], norm_l);
        let clearance_r = clearance(feet_world[1], norm_r);
        let desired_lz = ground_l.contact_z + clearance_l;
        let desired_rz = ground_r.contact_z + clearance_r;
        target_l.z = target_l.z + (desired_lz - target_l.z) * alpha_l;
        target_r.z = target_r.z + (desired_rz - target_r.z) * alpha_r;

        let push_l = compute_anti_clip_pushback_m(target_l.z, ground_l.contact_z, clearance_l);
        let push_r = compute_anti_clip_pushback_m(target_r.z, ground_r.contact_z, clearance_r);
        let (clamped_lz, ac_w_l) =
            self.anti_clip_l
                .step(target_l.z, desired_lz, push_l, alpha_l, clear_margin_m, dt);
        let (clamped_rz, ac_w_r) =
            self.anti_clip_r
                .step(target_r.z, desired_rz, push_r, alpha_r, clear_margin_m, dt);
        target_l.z = clamped_lz;
        target_r.z = clamped_rz;

        // Pelvis drop spring: lower pelvis toward lowest planted foot so neither leg hyperextends.
        let max_leg_reach = (upper_leg + lower_leg) * 0.96;
        let step_deadband = (0.008 * (upper_leg + lower_leg)).clamp(0.002, 0.02);

        let mut needed_drop = 0.0f32;
        if posture_eligible {
            for (thigh_id, anim_foot, target, alpha) in [
                (SKEL_L_THIGH, lf_pos, target_l, alpha_l),
                (SKEL_R_THIGH, rf_pos, target_r, alpha_r),
            ] {
                if alpha <= 0.05 {
                    continue;
                }
                // Reference standing ankle elevation: compare against `min(anim_foot.z, root_pos.z + heel_m)`
                // so live RAGE actors whose `actor.root.position.z` sits at ankle height
                // (`ground_z + heel_m == anim_foot.z`) never trigger a spurious `heel_m` pelvis drop
                // on flat ground, while genuine downward steps still drop the pelvis cleanly.
                let ref_foot_z = anim_foot.z.min(root_pos.z + heel_m);
                let raw_step_down = (ref_foot_z - target.z).max(0.0);
                if raw_step_down <= step_deadband {
                    continue;
                }
                let hip = find_tf(thigh_id)
                    .map(|tf| tf.position_vec3())
                    .unwrap_or_else(|| {
                        root_pos
                            + root_rot
                                * Vec3::new(
                                    0.0,
                                    0.0,
                                    actor.skeleton.pelvis_height_mm as f32 / 1000.0,
                                )
                    });
                let anim_dist = hip.distance(anim_foot);
                let dist = hip.distance(target);
                let reach_limit = max_leg_reach.max(anim_dist);
                if dist > reach_limit {
                    let excess = (dist - reach_limit) * alpha;
                    needed_drop = needed_drop.max(excess);
                }
                // Also support stepping down below the standing foot / ground reference.
                let step_down = (raw_step_down - step_deadband) * alpha;
                needed_drop = needed_drop.max(step_down);
            }
        }
        let clamped_drop = needed_drop.clamp(0.0, 0.35);
        let pelvis_z_offset = self.pelvis_spring.step(-clamped_drop, dt);

        // Compute zero-feedback anatomical knee pole hints purely from `(hip, foot_target)` and
        // horizontal actor facing (`-Y` forward) scaled by `upper_leg` — never feeding back the
        // previous tick's IK-mutated `SKEL_L_Calf`/`SKEL_R_Calf` position.
        let raw_fwd = root_rot * Vec3::NEG_Y;
        let fwd_xy = Vec3::new(raw_fwd.x, raw_fwd.y, 0.0).normalize_or(Vec3::NEG_Y);
        let pel_z = (actor.skeleton.pelvis_height_mm as f32 / 1000.0).max(0.20);
        let hip_half_x = ((actor.skeleton.hip_width_mm as f32 / 1000.0) * 0.28).clamp(0.06, 0.18);
        let pole_for = |thigh_id: u16, foot_target: Vec3, x_sign: f32| -> [f32; 3] {
            let hip = find_tf(thigh_id)
                .map(|tf| tf.position_vec3())
                .filter(|p| p.is_finite())
                .unwrap_or_else(|| {
                    root_pos + root_rot * Vec3::new(x_sign * hip_half_x, 0.0, pel_z)
                });
            let knee_mid = if foot_target.is_finite() {
                0.5 * (hip + foot_target)
            } else {
                root_pos + root_rot * Vec3::new(x_sign * hip_half_x, 0.0, pel_z * 0.5)
            };
            (knee_mid + fwd_xy * upper_leg).to_array()
        };

        let left_weight = alpha_l.max(ac_w_l);
        let right_weight = alpha_r.max(ac_w_r);

        let left_ankle_rot = (left_weight > 0.05)
            .then(|| clamp_ankle_tilt_quat(lf_tf.rotation_quat(), norm_l).to_array());
        let right_ankle_rot = (right_weight > 0.05)
            .then(|| clamp_ankle_tilt_quat(rf_tf.rotation_quat(), norm_r).to_array());

        let left_pole = pole_for(SKEL_L_THIGH, target_l, 1.0);
        let right_pole = pole_for(SKEL_R_THIGH, target_r, -1.0);

        // Validate leg IK reachability sanity (guarantees finite pins).
        let hip_l = find_tf(SKEL_L_THIGH)
            .map(|t| t.position_vec3())
            .unwrap_or(root_pos + Vec3::new(0.0, 0.0, pel_z));
        let _ik_check_l = solve_two_bone_ik(
            hip_l + Vec3::new(0.0, 0.0, pelvis_z_offset),
            target_l,
            Vec3::from_array(left_pole),
            upper_leg,
            lower_leg,
        );
        let _ = LimbSlot::LeftFoot;

        GroundingSolution {
            pelvis_delta_world: [0.0, 0.0, pelvis_z_offset],
            left_foot_target: (left_weight > 0.05)
                .then(|| (target_l.to_array(), left_pole, left_weight)),
            left_ankle_rot,
            right_foot_target: (right_weight > 0.05)
                .then(|| (target_r.to_array(), right_pole, right_weight)),
            right_ankle_rot,
            alpha_l,
            alpha_r,
            left_anti_clip_pushback_m: push_l,
            right_anti_clip_pushback_m: push_r,
            left_foot_hold: (target_l.to_array(), left_pole),
            right_foot_hold: (target_r.to_array(), right_pole),
            posture_foot_lock_eligibility: elig_blend,
        }
    }
}

/// Result of [`solve_paired_slope_placement`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PairedSlopePlacement {
    pub slope_deg: f32,
    pub contour_aligned: bool,
    pub resolved_yaw_rad: f32,
    pub pos_a: [f32; 3],
    pub pos_b: [f32; 3],
    pub shared_ref_z: f32,
    pub z_adjustment_a_m: f32,
    pub z_adjustment_b_m: f32,
}

/// Solve slope-aware paired scene placement for two actors separated by `separation_m`.
///
/// - When `yaw_free` is `true` and slope exceeds `6°`: automatically rotates the pair axis
///   perpendicular to the slope gradient (contour-aligned), choosing the contour heading
///   closest to `preferred_yaw_rad` so both partners stand on level contour elevation!
/// - When `yaw_free` is `false` (yaw is fixed, e.g. against a wall/furniture): computes a
///   **shared paired reference elevation** splitting up to `±10 cm` (`±0.10 m`) across the two
///   partners so neither actor floats or sinks excessively.
#[allow(clippy::too_many_arguments)]
pub fn solve_paired_slope_placement(
    midpoint_world: Vec3,
    ground_normal: Vec3,
    ground_z_a: f32,
    ground_z_b: f32,
    separation_m: f32,
    yaw_free: bool,
    preferred_yaw_rad: f32,
) -> PairedSlopePlacement {
    let mid = if midpoint_world.is_finite() {
        midpoint_world
    } else {
        Vec3::ZERO
    };
    let n = sanitize_ground_normal(ground_normal.to_array());
    let slope = slope_deg(n);
    let sep = if separation_m.is_finite() {
        separation_m.max(0.0)
    } else {
        0.5
    };
    let pref_yaw = if preferred_yaw_rad.is_finite() {
        preferred_yaw_rad
    } else {
        0.0
    };
    let gz_a = if ground_z_a.is_finite() {
        ground_z_a
    } else {
        mid.z
    };
    let gz_b = if ground_z_b.is_finite() {
        ground_z_b
    } else {
        mid.z
    };

    // Canonical `-Y` forward: heading `theta` points along `(sin(theta), -cos(theta), 0)`.
    let yaw_to_dir = |theta: f32| Vec3::new(theta.sin(), -theta.cos(), 0.0);
    let dir_to_yaw = |d: Vec3| d.x.atan2(-d.y);

    if yaw_free && slope > PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG {
        // Horizontal slope gradient `g = (-n.x, -n.y, 0)` (downhill). Contour is perpendicular!
        let grad_xy = Vec3::new(-n.x, -n.y, 0.0);
        if grad_xy.length_squared() > 1e-8 {
            let g = grad_xy.normalize();
            let c1 = Vec3::new(-g.y, g.x, 0.0).normalize();
            let c2 = -c1;
            let pref_dir = yaw_to_dir(pref_yaw);
            let chosen_dir = if c1.dot(pref_dir) >= c2.dot(pref_dir) {
                c1
            } else {
                c2
            };
            let resolved_yaw = dir_to_yaw(chosen_dir);
            let half = sep * 0.5;
            let pa = Vec3::new(
                mid.x - chosen_dir.x * half,
                mid.y - chosen_dir.y * half,
                mid.z,
            );
            let pb = Vec3::new(
                mid.x + chosen_dir.x * half,
                mid.y + chosen_dir.y * half,
                mid.z,
            );
            return PairedSlopePlacement {
                slope_deg: slope,
                contour_aligned: true,
                resolved_yaw_rad: resolved_yaw,
                pos_a: pa.to_array(),
                pos_b: pb.to_array(),
                shared_ref_z: mid.z,
                z_adjustment_a_m: 0.0,
                z_adjustment_b_m: 0.0,
            };
        }
    }

    // Fixed yaw (or gentle slope <= 6 deg): split elevation difference up to ±0.10 m across partners.
    let dir = yaw_to_dir(pref_yaw);
    let half = sep * 0.5;
    let shared_ref_z = 0.5 * (gz_a + gz_b);
    let adj_a = (shared_ref_z - gz_a).clamp(
        -PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M,
        PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M,
    );
    let adj_b = (shared_ref_z - gz_b).clamp(
        -PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M,
        PAIRED_SLOPE_FIXED_YAW_MAX_SPLIT_M,
    );
    let pa = Vec3::new(mid.x - dir.x * half, mid.y - dir.y * half, gz_a + adj_a);
    let pb = Vec3::new(mid.x + dir.x * half, mid.y + dir.y * half, gz_b + adj_b);

    PairedSlopePlacement {
        slope_deg: slope,
        contour_aligned: false,
        resolved_yaw_rad: pref_yaw,
        pos_a: pa.to_array(),
        pos_b: pb.to_array(),
        shared_ref_z,
        z_adjustment_a_m: adj_a,
        z_adjustment_b_m: adj_b,
    }
}

/// Patella / kneeling knee bone contact radius above the ground surface (`55 mm`).
pub const KNEELING_KNEE_CONTACT_RADIUS_M: f32 = 0.055;
/// Resting ankle bone contact radius above the ground surface while kneeling (`60 mm`).
pub const KNEELING_ANKLE_CONTACT_RADIUS_M: f32 = 0.060;
/// Maximum pelvis slope pitch angle (`±25°`) for kneeling terrain alignment.
pub const MAX_KNEELING_PITCH_DEG: f32 = 25.0;
/// Maximum pelvis slope roll angle (`±20°`) for kneeling terrain alignment.
pub const MAX_KNEELING_ROLL_DEG: f32 = 20.0;
/// Maximum lateral anchor shift (`0.35 m`) evaluated by [`solve_obstacle_free_paired_staging`].
pub const STAGED_PAIR_MAX_LATERAL_OFFSET_M: f32 = 0.35;
/// Clearance radius (`0.35 m`) within which nearby obstacles bias limb IK poles away.
pub const POLE_AVOIDANCE_MARGIN_M: f32 = 0.35;

/// Output of [`solve_kneeling_terrain_adaptation`] for a kneeling actor on uneven or sloped ground.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KneelingGroundingOutput {
    /// Smooth pelvis root Z offset (m) bringing both thighs into comfortable kneeling reach.
    pub pelvis_offset_z_m: f32,
    /// Actor-local slope pitch alignment (radians, clamped to `±25°`).
    pub pelvis_pitch_rad: f32,
    /// Actor-local slope roll alignment (radians, clamped to `±20°`).
    pub pelvis_roll_rad: f32,
    /// Combined world-space slope-aligned pelvis orientation quaternion (`[x, y, z, w]`).
    pub pelvis_slope_rot: [f32; 4],
    /// Adapted world-space left knee (`SKEL_L_Calf`) contact target (`None` if left knee unplanted).
    pub left_knee_target: Option<[f32; 3]>,
    /// Adapted world-space right knee (`SKEL_R_Calf`) contact target (`None` if right knee unplanted).
    pub right_knee_target: Option<[f32; 3]>,
    /// Residual per-leg left knee Z adjustment (m) after applying `pelvis_offset_z_m`.
    pub left_knee_z_offset_m: f32,
    /// Residual per-leg right knee Z adjustment (m) after applying `pelvis_offset_z_m`.
    pub right_knee_z_offset_m: f32,
    /// Adapted world-space left ankle/shin (`SKEL_L_Foot`) resting target on the terrain slope.
    pub left_shin_target: Option<[f32; 3]>,
    /// Adapted world-space right ankle/shin (`SKEL_R_Foot`) resting target on the terrain slope.
    pub right_shin_target: Option<[f32; 3]>,
    /// Resolved terrain slope under the kneeling knees (degrees).
    pub slope_deg: f32,
    /// Worst-case vertical contact error across planted knees (millimeters).
    pub max_knee_error_mm: f32,
    /// `true` when at least one knee had a valid terrain contact sample.
    pub valid: bool,
}

impl Default for KneelingGroundingOutput {
    fn default() -> Self {
        Self {
            pelvis_offset_z_m: 0.0,
            pelvis_pitch_rad: 0.0,
            pelvis_roll_rad: 0.0,
            pelvis_slope_rot: [0.0, 0.0, 0.0, 1.0],
            left_knee_target: None,
            right_knee_target: None,
            left_knee_z_offset_m: 0.0,
            right_knee_z_offset_m: 0.0,
            left_shin_target: None,
            right_shin_target: None,
            slope_deg: 0.0,
            max_knee_error_mm: 0.0,
            valid: false,
        }
    }
}

/// Solve per-knee terrain adaptation for a kneeling actor using individual `left_knee` and
/// `right_knee` samples from [`ActorTerrainPerception`].
///
/// Computes a smooth pelvis root Z offset, slope pitch/roll alignment, and per-leg knee & shin
/// targets so both knees sit within `±10 mm` of uneven or sloped terrain without floating or
/// clipping.
pub fn solve_kneeling_terrain_adaptation(
    actor: &ActorSnapshot,
    bones: &[(u16, TransformPod)],
    terrain: &ActorTerrainPerception,
) -> KneelingGroundingOutput {
    let root_pos = {
        let p = actor.root.position_vec3();
        if p.is_finite() { p } else { Vec3::ZERO }
    };
    let root_rot = actor.root.rotation_quat();

    let find_bone = |bid: u16, fallback: Vec3| -> Vec3 {
        bones
            .iter()
            .find_map(|&(id, tf)| (id == bid).then(|| tf.position_vec3()))
            .filter(|p| p.is_finite())
            .unwrap_or(fallback)
    };

    let upper_leg_m = (f32::from(actor.skeleton.upper_leg_mm) / 1000.0).clamp(0.25, 0.70);
    let lower_leg_m = (f32::from(actor.skeleton.lower_leg_mm) / 1000.0).clamp(0.25, 0.70);

    let l_knee_pos = find_bone(
        SKEL_L_CALF,
        root_pos + root_rot * Vec3::new(0.11, -0.02, KNEELING_KNEE_CONTACT_RADIUS_M),
    );
    let r_knee_pos = find_bone(
        SKEL_R_CALF,
        root_pos + root_rot * Vec3::new(-0.11, -0.02, KNEELING_KNEE_CONTACT_RADIUS_M),
    );
    let l_foot_pos = find_bone(
        SKEL_L_FOOT,
        l_knee_pos + root_rot * Vec3::new(0.0, lower_leg_m * 0.90, 0.01),
    );
    let r_foot_pos = find_bone(
        SKEL_R_FOOT,
        r_knee_pos + root_rot * Vec3::new(0.0, lower_leg_m * 0.90, 0.01),
    );

    // Detect half-kneeling where one knee is intentionally raised > 15 cm above the other.
    let knee_split_anim = l_knee_pos.z - r_knee_pos.z;
    let l_planted = terrain.left_knee.valid
        && terrain.left_knee.ground_z.is_finite()
        && !(terrain.right_knee.valid && knee_split_anim > 0.15);
    let r_planted = terrain.right_knee.valid
        && terrain.right_knee.ground_z.is_finite()
        && !(terrain.left_knee.valid && -knee_split_anim > 0.15);

    if !l_planted && !r_planted {
        return KneelingGroundingOutput {
            pelvis_slope_rot: root_rot.to_array(),
            ..KneelingGroundingOutput::default()
        };
    }

    let l_desired_z = l_planted.then_some(terrain.left_knee.ground_z + KNEELING_KNEE_CONTACT_RADIUS_M);
    let r_desired_z = r_planted.then_some(terrain.right_knee.ground_z + KNEELING_KNEE_CONTACT_RADIUS_M);

    let delta_l = l_desired_z.map(|z| z - l_knee_pos.z);
    let delta_r = r_desired_z.map(|z| z - r_knee_pos.z);

    // Maximum physiological per-leg knee vertical offset relative to the shifted pelvis.
    let max_leg_adj = (0.45 * upper_leg_m).clamp(0.12, 0.28);
    let max_pelvis_shift = 0.45f32;

    let raw_pelvis_offset = match (delta_l, delta_r) {
        (Some(dl), Some(dr)) => {
            // Smooth midpoint shift keeps both thighs balanced; if one knee requires more than
            // `max_leg_adj`, bias pelvis toward the deeper requirement so both stay reachable.
            let mid = 0.5 * (dl + dr);
            let lo_bound = (dl - max_leg_adj).max(dr - max_leg_adj);
            let hi_bound = (dl + max_leg_adj).min(dr + max_leg_adj);
            if lo_bound <= hi_bound {
                mid.clamp(lo_bound, hi_bound)
            } else {
                // Terrain height split exceeds `2 * max_leg_adj`; center between both extremes.
                mid
            }
        }
        (Some(d), None) | (None, Some(d)) => d,
        (None, None) => 0.0,
    };
    let pelvis_offset_z_m = raw_pelvis_offset.clamp(-max_pelvis_shift, max_pelvis_shift);

    let solve_knee = |knee_pos: Vec3, desired_z: Option<f32>| -> (Option<[f32; 3]>, f32, f32) {
        let Some(target_z) = desired_z else {
            return (None, 0.0, 0.0);
        };
        let post_pelvis_z = knee_pos.z + pelvis_offset_z_m;
        let leg_adj = (target_z - post_pelvis_z).clamp(-max_leg_adj, max_leg_adj);
        let final_z = post_pelvis_z + leg_adj;
        let err_mm = (final_z - target_z).abs() * 1000.0;
        (Some([knee_pos.x, knee_pos.y, final_z]), leg_adj, err_mm)
    };

    let (left_knee_target, left_knee_z_offset_m, err_l_mm) = solve_knee(l_knee_pos, l_desired_z);
    let (right_knee_target, right_knee_z_offset_m, err_r_mm) = solve_knee(r_knee_pos, r_desired_z);
    let max_knee_error_mm = err_l_mm.max(err_r_mm);

    // Solve shin/ankle resting targets along the local terrain plane behind each planted knee.
    let solve_shin = |knee_target: Option<[f32; 3]>,
                      knee_pos: Vec3,
                      foot_pos: Vec3,
                      knee_sample: &backlot_bridge::TerrainContactSample,
                      foot_sample: &backlot_bridge::TerrainContactSample|
     -> Option<[f32; 3]> {
        let kt = Vec3::from_array(knee_target?);
        let knee_n = sanitize_ground_normal(knee_sample.normal);
        let mut shin_xy = Vec3::new(foot_pos.x - knee_pos.x, foot_pos.y - knee_pos.y, 0.0);
        if shin_xy.length_squared() <= 1e-6 {
            shin_xy = root_rot * Vec3::new(0.0, lower_leg_m * 0.90, 0.0);
            shin_xy.z = 0.0;
        }
        let shin_horiz_len = shin_xy.length().clamp(0.18, lower_leg_m);
        let shin_dir_xy = shin_xy.normalize_or(Vec3::Y);
        let fx = kt.x + shin_dir_xy.x * shin_horiz_len;
        let fy = kt.y + shin_dir_xy.y * shin_horiz_len;

        // Plane elevation extrapolated from knee sample along shin direction, blended with direct
        // foot terrain sample when valid so shins neither float nor clip into sloped ground.
        let plane_dz = -(knee_n.x * (fx - kt.x) + knee_n.y * (fy - kt.y)) / knee_n.z.max(0.35);
        let plane_foot_z = (knee_sample.ground_z + plane_dz) + KNEELING_ANKLE_CONTACT_RADIUS_M;
        let target_z = if foot_sample.valid && foot_sample.ground_z.is_finite() {
            let direct_z = foot_sample.ground_z + KNEELING_ANKLE_CONTACT_RADIUS_M;
            // Keep shin seated on the higher of the local plane and direct sample so ankle never clips.
            direct_z.max(plane_foot_z - 0.015)
        } else {
            plane_foot_z
        };
        Some([fx, fy, target_z])
    };

    let left_shin_target = solve_shin(
        left_knee_target,
        l_knee_pos,
        l_foot_pos,
        &terrain.left_knee,
        &terrain.left_foot,
    );
    let right_shin_target = solve_shin(
        right_knee_target,
        r_knee_pos,
        r_foot_pos,
        &terrain.right_knee,
        &terrain.right_foot,
    );

    // Combine sampled knee surface normals + lateral roll implied by knee height split.
    let mut n_sum = Vec3::ZERO;
    if l_planted {
        n_sum += sanitize_ground_normal(terrain.left_knee.normal);
    }
    if r_planted {
        n_sum += sanitize_ground_normal(terrain.right_knee.normal);
    }
    let mut avg_n = if n_sum.length_squared() > 1e-8 {
        n_sum.normalize()
    } else {
        sanitize_ground_normal(terrain.avg_normal)
    };

    // Incorporate cross-knee step/slope gradient into pelvis roll when both knees are planted.
    let local_n = (root_rot.inverse() * avg_n).normalize_or(Vec3::Z);
    let align_local = Quat::from_rotation_arc(Vec3::Z, local_n);
    let (raw_pitch, mut raw_roll, _) = align_local.to_euler(EulerRot::XYZ);

    if l_planted && r_planted {
        let local_l = root_rot.inverse() * l_knee_pos;
        let local_r = root_rot.inverse() * r_knee_pos;
        let dx = (local_l.x - local_r.x).abs().max(0.14);
        let dz = terrain.left_knee.ground_z - terrain.right_knee.ground_z;
        let step_roll = (-dz / dx).atan();
        // Blend step-induced roll when knee normals are flatter than the height difference (e.g.
        // left knee on a curb/stone and right knee on flat dirt).
        if step_roll.abs() > raw_roll.abs() {
            raw_roll = step_roll;
            let tilted_local =
                Quat::from_euler(EulerRot::XYZ, raw_pitch, raw_roll, 0.0) * Vec3::Z;
            avg_n = (root_rot * tilted_local).normalize_or(avg_n);
        }
    }

    let max_pitch = MAX_KNEELING_PITCH_DEG.to_radians();
    let max_roll = MAX_KNEELING_ROLL_DEG.to_radians();
    let pelvis_pitch_rad = raw_pitch.clamp(-max_pitch, max_pitch);
    let pelvis_roll_rad = raw_roll.clamp(-max_roll, max_roll);
    let pelvis_slope_rot = (root_rot
        * Quat::from_euler(EulerRot::XYZ, pelvis_pitch_rad, pelvis_roll_rad, 0.0))
    .normalize();

    KneelingGroundingOutput {
        pelvis_offset_z_m,
        pelvis_pitch_rad,
        pelvis_roll_rad,
        pelvis_slope_rot: pelvis_slope_rot.to_array(),
        left_knee_target,
        right_knee_target,
        left_knee_z_offset_m,
        right_knee_z_offset_m,
        left_shin_target,
        right_shin_target,
        slope_deg: slope_deg(avg_n),
        max_knee_error_mm,
        valid: true,
    }
}

/// Closest point and signed distance from world point `p` to an oriented [`WorldObstacle`] box,
/// plus the outward world normal.
fn obstacle_closest_point_and_normal(obs: &WorldObstacle, p: Vec3) -> (Vec3, Vec3, f32) {
    let center = Vec3::from_array(obs.center_world);
    let half = Vec3::from_array(obs.half_extents).abs();
    let raw_q = Quat::from_xyzw(
        obs.rotation[0],
        obs.rotation[1],
        obs.rotation[2],
        obs.rotation[3],
    );
    let rot = if raw_q.is_finite() && raw_q.length_squared() > 1e-8 {
        raw_q.normalize()
    } else {
        Quat::IDENTITY
    };
    let local = rot.inverse() * (p - center);
    let clamped = local.clamp(-half, half);
    let delta = local - clamped;
    let dist_sq = delta.length_squared();
    if dist_sq > 1e-10 {
        let dist = dist_sq.sqrt();
        let normal = (rot * (delta / dist)).normalize_or(Vec3::Z);
        (center + rot * clamped, normal, dist)
    } else {
        // Point lies inside (or on the face of) the box: push out along nearest face.
        let pen = half - local.abs();
        let axis = if pen.x <= pen.y && pen.x <= pen.z {
            0
        } else if pen.y <= pen.z {
            1
        } else {
            2
        };
        let sign = if local[axis] >= 0.0 { 1.0 } else { -1.0 };
        let mut c = local;
        c[axis] = sign * half[axis];
        let mut n = Vec3::ZERO;
        n[axis] = sign;
        (center + rot * c, (rot * n).normalize_or(Vec3::Z), -pen[axis])
    }
}

/// Horizontal signed distance from cylinder `(p.x, p.y)` over vertical span `[z_lo, z_hi]` to an
/// obstacle's oriented bounding box. Returns `None` if the obstacle does not overlap vertically.
fn obstacle_horizontal_signed_dist(
    obs: &WorldObstacle,
    p_xy: Vec3,
    z_lo: f32,
    z_hi: f32,
) -> Option<f32> {
    let center = Vec3::from_array(obs.center_world);
    let half = Vec3::from_array(obs.half_extents).abs();
    if !center.is_finite() || !half.is_finite() {
        return None;
    }
    let raw_q = Quat::from_xyzw(
        obs.rotation[0],
        obs.rotation[1],
        obs.rotation[2],
        obs.rotation[3],
    );
    let rot = if raw_q.is_finite() && raw_q.length_squared() > 1e-8 {
        raw_q.normalize()
    } else {
        Quat::IDENTITY
    };
    let world_half_z = (rot * Vec3::X).z.abs() * half.x
        + (rot * Vec3::Y).z.abs() * half.y
        + (rot * Vec3::Z).z.abs() * half.z;
    if center.z + world_half_z < z_lo || center.z - world_half_z > z_hi {
        return None;
    }
    let sample_z = center.z.clamp(z_lo, z_hi);
    let local = rot.inverse() * (Vec3::new(p_xy.x, p_xy.y, sample_z) - center);
    let dx = local.x.abs() - half.x;
    let dy = local.y.abs() - half.y;
    let dist = if dx > 0.0 || dy > 0.0 {
        dx.max(0.0).hypot(dy.max(0.0))
    } else {
        dx.max(dy)
    };
    Some(dist)
}

/// Deepest horizontal penetration (m) of the fixed paired placement `pos_a` / `pos_b` into any
/// obstacle `include` accepts: both actor cylinders at `actor_radius_m` plus three thin corridor
/// samples between them, over the same vertical band as
/// [`solve_obstacle_free_paired_staging_on_ground`]. `0.0` means the placement is clear. Unlike
/// the solver this never proposes another placement: it is a verdict on the one given.
pub fn paired_placement_max_penetration_m(
    pos_a: Vec3,
    pos_b: Vec3,
    actor_radius_m: f32,
    obstacles: &[WorldObstacle],
    include: impl Fn(&WorldObstacle) -> bool,
) -> f32 {
    if !pos_a.is_finite() || !pos_b.is_finite() {
        return 0.0;
    }
    let radius = if actor_radius_m.is_finite() {
        actor_radius_m.clamp(0.10, 0.75)
    } else {
        0.30
    };
    let z_lo = pos_a.z.min(pos_b.z) + 0.05;
    let z_hi = pos_a.z.max(pos_b.z) + 1.80;
    let samples = [
        (pos_a, radius),
        (pos_b, radius),
        (pos_a.lerp(pos_b, 0.25), radius * 0.35),
        (pos_a.lerp(pos_b, 0.50), radius * 0.35),
        (pos_a.lerp(pos_b, 0.75), radius * 0.35),
    ];
    let mut max_pen = 0.0f32;
    for obs in obstacles.iter().filter(|o| include(o)) {
        for (pt, r_req) in samples {
            if let Some(sdist) = obstacle_horizontal_signed_dist(obs, pt, z_lo, z_hi) {
                let pen = r_req - sdist;
                if pen.is_finite() && pen > max_pen {
                    max_pen = pen;
                }
            }
        }
    }
    max_pen
}

/// Smallest horizontal clearance (m) from `pos` to any obstacle `include` accepts over an
/// actor-height band above `pos` (`10.0` when none overlaps).
pub fn horizontal_clearance_filtered_m(
    pos: Vec3,
    obstacles: &[WorldObstacle],
    include: impl Fn(&WorldObstacle) -> bool,
) -> f32 {
    let mut min_d = 10.0f32;
    if !pos.is_finite() {
        return min_d;
    }
    for obs in obstacles.iter().filter(|o| include(o)) {
        if let Some(d) = obstacle_horizontal_signed_dist(obs, pos, pos.z + 0.08, pos.z + 1.80) {
            if d.is_finite() {
                min_d = min_d.min(d);
            }
        }
    }
    min_d
}

/// Shortest signed angular difference `(a - b)` wrapped into `[-PI, PI]`.
fn shortest_angle_diff_rad(a: f32, b: f32) -> f32 {
    let mut d = (a - b) % std::f32::consts::TAU;
    if d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    } else if d < -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

/// Result of [`solve_obstacle_free_paired_staging`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StagedPairPlacement {
    /// Selected midpoint anchor (world space, including any lateral offset `<= 0.35 m`).
    pub anchor_pos: [f32; 3],
    /// Selected pair axis heading (radians, canonical `-Y` forward).
    pub resolved_yaw_rad: f32,
    /// Absolute angular deviation from `preferred_yaw_rad` (radians).
    pub yaw_deviation_rad: f32,
    /// Applied horizontal anchor offset `[dx, dy]` in meters (`hypot(dx, dy) <= 0.35 m`).
    pub lateral_offset_m: [f32; 2],
    /// World placement for partner A (`anchor - 0.5 * sep * dir`).
    pub pos_a: [f32; 3],
    /// World placement for partner B (`anchor + 0.5 * sep * dir`).
    pub pos_b: [f32; 3],
    /// Representative terrain slope angle at the staging site (degrees).
    pub slope_deg: f32,
    /// `true` when the chosen yaw aligns perpendicular to a steep terrain slope (`> 6°`).
    pub contour_aligned: bool,
    /// `true` when the selected placement has zero AABB interpenetration with all obstacles.
    pub obstruction_free: bool,
    /// Minimum horizontal surface clearance (m) from any perceived obstacle (`10.0` if none).
    pub min_clearance_m: f32,
    /// Maximum AABB penetration depth (m); exact `0.0` whenever `obstruction_free == true`.
    pub max_penetration_m: f32,
}

/// Evaluate candidate yaws (`0°`, contour slope yaw, `±30°`, `±60°`, `±90°`, `±120°`, `±150°`,
/// `180°`) and small lateral offsets (`<= 0.35 m`) against `perception.obstacles` AABBs & terrain
/// slope, choosing the minimum-deviation obstruction-free placement with zero AABB
/// interpenetration.
pub fn solve_obstacle_free_paired_staging(
    anchor_pos: Vec3,
    preferred_yaw_rad: f32,
    separation_m: f32,
    actor_radius_m: f32,
    perception: &WorldPerceptionSnapshot,
) -> StagedPairPlacement {
    solve_obstacle_free_paired_staging_with_ignore(
        anchor_pos,
        preferred_yaw_rad,
        separation_m,
        actor_radius_m,
        perception,
        None,
    )
}

/// Obstacle-free paired staging solver with optional `ignore_entity` so a matched contextual
/// furniture anchor (chair, bench, table, counter) never repels the scene staged directly on it.
pub fn solve_obstacle_free_paired_staging_with_ignore(
    anchor_pos: Vec3,
    preferred_yaw_rad: f32,
    separation_m: f32,
    actor_radius_m: f32,
    perception: &WorldPerceptionSnapshot,
    ignore_entity: Option<EntityHandle>,
) -> StagedPairPlacement {
    solve_obstacle_free_paired_staging_on_ground(
        anchor_pos,
        preferred_yaw_rad,
        separation_m,
        actor_radius_m,
        perception,
        ignore_entity,
        None,
    )
}

/// Obstacle-free paired staging solver with an explicit staging-site ground normal.
///
/// `perception.actor_terrain` holds one entry per *perceived* actor, which includes bystanders
/// that are not part of the scene being staged. Callers that know which actors they are staging
/// pass the normal of the ground under those actors as `site_ground_normal`, so a bystander on a
/// nearby bank or staircase cannot tilt the staging plane or trigger contour alignment. `None`
/// keeps the legacy behaviour (average over every perceived actor).
pub fn solve_obstacle_free_paired_staging_on_ground(
    anchor_pos: Vec3,
    preferred_yaw_rad: f32,
    separation_m: f32,
    actor_radius_m: f32,
    perception: &WorldPerceptionSnapshot,
    ignore_entity: Option<EntityHandle>,
    site_ground_normal: Option<Vec3>,
) -> StagedPairPlacement {
    let base_anchor = if anchor_pos.is_finite() {
        anchor_pos
    } else {
        Vec3::ZERO
    };
    let pref_yaw = if preferred_yaw_rad.is_finite() {
        preferred_yaw_rad
    } else {
        0.0
    };
    let sep = if separation_m.is_finite() {
        separation_m.max(0.0)
    } else {
        0.7
    };
    let radius = if actor_radius_m.is_finite() {
        actor_radius_m.clamp(0.10, 0.75)
    } else {
        0.30
    };

    // Representative terrain normal: the caller's staging-site normal when given, otherwise the
    // average over every perceived actor.
    let ground_n = if let Some(n) = site_ground_normal {
        sanitize_ground_normal(n.to_array())
    } else {
        let mut n_sum = Vec3::ZERO;
        for t in &perception.actor_terrain {
            let n = sanitize_ground_normal(t.avg_normal);
            n_sum += n;
        }
        if n_sum.length_squared() > 1e-8 {
            n_sum.normalize()
        } else {
            Vec3::Z
        }
    };
    let site_slope_deg = slope_deg(ground_n);

    // Canonical `-Y` forward: heading `theta` points along `(sin(theta), -cos(theta), 0)`.
    let yaw_to_dir = |theta: f32| Vec3::new(theta.sin(), -theta.cos(), 0.0);
    let dir_to_yaw = |d: Vec3| d.x.atan2(-d.y);

    // Build candidate yaw list: 0°, contour slope yaws (when sloped), ±30°, ±60°, ±90°, ±120°, ±150°, 180°.
    let mut candidate_yaws: Vec<(f32, bool)> = Vec::with_capacity(14);
    candidate_yaws.push((pref_yaw, false));

    let mut contour_yaws: [Option<f32>; 2] = [None, None];
    let grad_xy = Vec3::new(-ground_n.x, -ground_n.y, 0.0);
    if grad_xy.length_squared() > 1e-6 {
        let g = grad_xy.normalize();
        let c1 = Vec3::new(-g.y, g.x, 0.0).normalize();
        let c2 = -c1;
        let y1 = dir_to_yaw(c1);
        let y2 = dir_to_yaw(c2);
        contour_yaws = [Some(y1), Some(y2)];
        candidate_yaws.push((y1, true));
        candidate_yaws.push((y2, true));
    }

    const REL_YAW_DEGS: [f32; 11] = [
        30.0, -30.0, 60.0, -60.0, 90.0, -90.0, 120.0, -120.0, 150.0, -150.0, 180.0,
    ];
    for deg in REL_YAW_DEGS {
        let y = pref_yaw + deg.to_radians();
        let is_contour = contour_yaws
            .iter()
            .flatten()
            .any(|&cy| shortest_angle_diff_rad(y, cy).abs() < 2.5f32.to_radians());
        candidate_yaws.push((y, is_contour));
    }

    // Build candidate lateral offsets (zero offset first, then 8 azimuths at 0.15/0.25/0.35 m, plus
    // obstacle pushout normals at 0.15/0.25/0.35 m).
    let mut candidate_offsets: Vec<[f32; 2]> = Vec::with_capacity(32);
    candidate_offsets.push([0.0, 0.0]);
    for dist in [0.15f32, 0.25, STAGED_PAIR_MAX_LATERAL_OFFSET_M] {
        for k in 0..8 {
            let a = (k as f32) * std::f32::consts::FRAC_PI_4;
            candidate_offsets.push([dist * a.cos(), dist * a.sin()]);
        }
    }
    for obs in &perception.obstacles {
        let n = Vec3::new(obs.normal_toward_actor[0], obs.normal_toward_actor[1], 0.0);
        if n.length_squared() > 1e-6 {
            let u = n.normalize();
            for dist in [0.15f32, 0.25, STAGED_PAIR_MAX_LATERAL_OFFSET_M] {
                candidate_offsets.push([u.x * dist, u.y * dist]);
            }
        }
    }

    let ground_z_at = |x: f32, y: f32| -> f32 {
        base_anchor.z
            - (ground_n.x * (x - base_anchor.x) + ground_n.y * (y - base_anchor.y))
                / ground_n.z.max(0.25)
    };

    let eval_candidate = |yaw: f32, is_contour: bool, off: [f32; 2]| -> (StagedPairPlacement, f32) {
        let mid_x = base_anchor.x + off[0];
        let mid_y = base_anchor.y + off[1];
        let mid_z = ground_z_at(mid_x, mid_y);
        let dir = yaw_to_dir(yaw);
        let half = sep * 0.5;
        let ax = mid_x - dir.x * half;
        let ay = mid_y - dir.y * half;
        let bx = mid_x + dir.x * half;
        let by = mid_y + dir.y * half;
        let az = ground_z_at(ax, ay);
        let bz = ground_z_at(bx, by);

        let z_lo = az.min(bz) + 0.05;
        let z_hi = az.max(bz) + 1.80;
        let pa = Vec3::new(ax, ay, az);
        let pb = Vec3::new(bx, by, bz);

        let mut max_pen = 0.0f32;
        let mut min_clear = 10.0f32;

        // Test both actor cylinders (full radius) + 3 interior corridor points (preventing a wall
        // or table from bisecting the pair between A and B).
        let samples = [
            (pa, radius),
            (pb, radius),
            (pa.lerp(pb, 0.25), radius * 0.35),
            (pa.lerp(pb, 0.50), radius * 0.35),
            (pa.lerp(pb, 0.75), radius * 0.35),
        ];

        for obs in &perception.obstacles {
            if let (Some(ign), Some(ent)) = (ignore_entity, obs.entity) {
                if ign == ent {
                    continue;
                }
            }
            for (pt, r_req) in samples {
                if let Some(sdist) = obstacle_horizontal_signed_dist(obs, pt, z_lo, z_hi) {
                    let clearance = sdist - r_req;
                    if clearance < min_clear {
                        min_clear = clearance;
                    }
                    let pen = (-clearance).max(0.0);
                    if pen > max_pen {
                        max_pen = pen;
                    }
                }
            }
        }

        let obstruction_free = max_pen <= 1e-5;
        let yaw_dev = shortest_angle_diff_rad(yaw, pref_yaw).abs();
        let off_len = off[0].hypot(off[1]);
        let dz_split = (az - bz).abs();
        let slope_penalty = if site_slope_deg > PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG {
            20.0 * dz_split
        } else {
            0.0
        };
        // Prefer rotation at the exact anchor over drifting laterally; penalize any penetration
        // heavily so every obstruction-free candidate strictly beats any penetrating candidate.
        let pen_penalty = if obstruction_free {
            0.0
        } else {
            1_000.0 + 100.0 * max_pen
        };
        let cost = pen_penalty + yaw_dev + 10.0 * off_len + slope_penalty;

        let placement = StagedPairPlacement {
            anchor_pos: [mid_x, mid_y, mid_z],
            resolved_yaw_rad: yaw,
            yaw_deviation_rad: yaw_dev,
            lateral_offset_m: off,
            pos_a: pa.to_array(),
            pos_b: pb.to_array(),
            slope_deg: site_slope_deg,
            contour_aligned: is_contour && site_slope_deg > PAIRED_SLOPE_CONTOUR_THRESHOLD_DEG,
            obstruction_free,
            min_clearance_m: min_clear,
            max_penetration_m: if obstruction_free { 0.0 } else { max_pen },
        };
        (placement, cost)
    };

    let mut best: Option<(StagedPairPlacement, f32)> = None;
    for &off in &candidate_offsets {
        for &(yaw, is_contour) in &candidate_yaws {
            let cand = eval_candidate(yaw, is_contour, off);
            if best.is_none_or(|b| cand.1 < b.1) {
                best = Some(cand);
            }
        }
    }

    best.map(|(p, _)| p).unwrap_or_else(|| {
        eval_candidate(pref_yaw, false, [0.0, 0.0]).0
    })
}

/// Bias a world-space limb IK pole hint (`default_pole`) away from nearby [`WorldObstacle`] AABBs
/// (tables, walls, pillars, vehicles) so reaching arms bow cleanly clear without clipping.
pub fn compute_obstacle_avoidance_pole_bias(
    shoulder_pos: Vec3,
    hand_target: Vec3,
    default_pole: Vec3,
    obstacles: &[WorldObstacle],
) -> Vec3 {
    if !shoulder_pos.is_finite() || !hand_target.is_finite() || !default_pole.is_finite() {
        return if default_pole.is_finite() {
            default_pole
        } else {
            Vec3::ZERO
        };
    }
    if obstacles.is_empty() {
        return default_pole;
    }
    let axis = hand_target - shoulder_pos;
    let axis_len = axis.length();
    if !axis_len.is_finite() || axis_len <= 1e-4 {
        return default_pole;
    }
    let dir = axis / axis_len;
    let mid = 0.5 * (shoulder_pos + hand_target);

    let pole_rel = default_pole - shoulder_pos;
    let pole_perp = pole_rel - dir * pole_rel.dot(dir);
    let pole_perp_len = pole_perp.length();
    let bend_dir = if pole_perp_len > 1e-5 {
        pole_perp / pole_perp_len
    } else {
        let up = Vec3::Z - dir * dir.z;
        if up.length_squared() > 1e-6 {
            up.normalize()
        } else {
            Vec3::X
        }
    };

    // Approximate mid-joint (elbow) position along the default bend plane.
    let elbow_bow_m = (0.30 * axis_len).clamp(0.08, 0.25);
    let est_elbow = mid + bend_dir * elbow_bow_m;

    let mut total_push = Vec3::ZERO;
    for obs in obstacles {
        let center = Vec3::from_array(obs.center_world);
        let half = Vec3::from_array(obs.half_extents);
        if !center.is_finite() || !half.is_finite() {
            continue;
        }
        let (_, n_elbow, d_elbow) = obstacle_closest_point_and_normal(obs, est_elbow);
        let (_, n_mid, d_mid) = obstacle_closest_point_and_normal(obs, mid);
        let (away, signed_dist) = if d_elbow <= d_mid {
            (n_elbow, d_elbow)
        } else {
            (n_mid, d_mid)
        };
        if signed_dist >= POLE_AVOIDANCE_MARGIN_M {
            continue;
        }

        // Project repulsion perpendicular to the shoulder->hand axis so the pole never collapses
        // onto the limb line.
        let mut away_perp = away - dir * away.dot(dir);
        if away_perp.length_squared() <= 1e-6 {
            // Obstacle lies directly along the limb axis: bias upward (+Z) perpendicular to dir.
            away_perp = Vec3::Z - dir * dir.z;
            if away_perp.length_squared() <= 1e-6 {
                away_perp = Vec3::X - dir * dir.x;
            }
        }
        let away_u = away_perp.normalize_or(Vec3::Z);
        let proximity =
            ((POLE_AVOIDANCE_MARGIN_M - signed_dist) / POLE_AVOIDANCE_MARGIN_M).clamp(0.0, 2.0);
        // Smooth quadratic ramp for gentle proximity bowing and decisive push when close/inside.
        let magnitude = 0.65 * proximity * proximity + 0.15 * proximity;
        total_push += away_u * magnitude;
    }

    if total_push.length_squared() <= 1e-10 {
        return default_pole;
    }

    let mut biased = default_pole + total_push;
    // Guard against pole-collinearity if repulsion opposed the default pole head-on.
    let new_rel = biased - shoulder_pos;
    let new_perp = new_rel - dir * new_rel.dot(dir);
    if new_perp.length() < 0.15 {
        let push_u = total_push.normalize_or(bend_dir);
        biased = mid + push_u * pole_perp_len.max(0.35);
    }
    biased
}

#[cfg(test)]
mod tests {
    use backlot_bridge::{
        bones::{default_biped_bones, SKEL_L_FOOT, SKEL_PELVIS, SKEL_R_FOOT},
        AnatomyIdentityKey, ProbeEntityKind, WearableFlags,
    };

    use super::*;
    use crate::bclip::{BclipHeader, BclipTrack, BCLIP_VERSION};

    fn make_actor(handle: EntityHandle, root: TransformPod, skel: SkeletonMetrics) -> ActorSnapshot {
        ActorSnapshot {
            handle,
            actor_seed: 1,
            archetype_hash: 0x1000,
            root,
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

    fn make_standing_kick_bclip() -> Bclip {
        // 30 fps, 30 frames (1.0s): left foot planted, right thigh swings up to kick in middle frames.
        let frames = 30usize;
        let mut r_thigh_rots = Vec::with_capacity(frames);
        for f in 0..frames {
            let kick_angle = if (10..=20).contains(&f) {
                -1.15f32 // lift right leg forward/up well above ground!
            } else {
                0.0
            };
            r_thigh_rots.push(Quat::from_rotation_x(kick_angle).to_array());
        }
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: frames as u32,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1000,
                clip_id_hash: 0xAA01,
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_R_THIGH,
                translations: None,
                rotations: Some(r_thigh_rots),
            }],
            root_motion: None,
            markers: Vec::new(),
        }
    }

    #[test]
    fn auto_foot_lock_gates_seated_prone_and_protects_independent_kicks() {
        let skel = SkeletonMetrics::preset_average();
        let kick_clip = make_standing_kick_bclip();

        // Standing kick: left foot stays locked while right foot unlocks during kick!
        let curve = extract_foot_lock_curve(&kick_clip, skel, Some(PostureState::Standing));
        assert!(curve.posture_eligible);
        let (al_mid, ar_mid) = curve.sample(0.50, false);
        assert!(al_mid > 0.85, "stance left foot must remain locked, got {al_mid}");
        assert!(ar_mid < 0.25, "kicking right foot must unlock, got {ar_mid}");

        // Seated & Prone posture hints NEVER false-lock dangling feet!
        let seated = extract_foot_lock_curve(&kick_clip, skel, Some(PostureState::Seated));
        assert!(!seated.posture_eligible);
        assert_eq!(seated.sample(0.5, false), (0.0, 0.0));

        let prone = extract_foot_lock_curve(&kick_clip, skel, Some(PostureState::Prone));
        assert!(!prone.posture_eligible);
        assert_eq!(prone.sample(0.5, false), (0.0, 0.0));

        // Elevated dangling feet without posture hint: pelvis lifted +0.40m -> min_foot_z_rel_root >= 0.12m -> rejected!
        let dangling_clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 30,
                bone_count: 1,
                frame_count: 10,
                marker_count: 0,
                reserved: 0,
                duration_ms: 333,
                clip_id_hash: 0xAA02,
            },
            tracks: vec![BclipTrack {
                bone_id: SKEL_PELVIS,
                translations: Some(vec![[0.0, 0.0, 1.35]; 10]),
                rotations: None,
            }],
            root_motion: None,
            markers: Vec::new(),
        };
        let dangling = extract_foot_lock_curve(&dangling_clip, skel, None);
        assert!(
            !dangling.posture_eligible,
            "feet dangling >= 0.12m above root must never false-lock"
        );
    }

    #[test]
    fn moving_wagon_entity_local_latch_has_zero_sliding_at_15_mps() {
        let wagon_handle = EntityHandle::new(500, 1);
        let mut latch = FootPlantLatch::default();
        let dt = 1.0 / 60.0;
        let wagon_speed = 15.0f32; // 15 m/s (~54 km/h train/wagon)
        let local_foot_on_deck = Vec3::new(0.15, 0.40, 0.85);

        let mut max_local_drift = 0.0f32;
        for step in 0..60 {
            let t = step as f32 * dt;
            let wagon_pos = Vec3::new(wagon_speed * t, 2.0, 0.0);
            let wagon_rot = Quat::from_rotation_z(0.15 * t); // curved track rotation too!
            let wagon_tf = TransformPod::from_glam(wagon_pos, wagon_rot);
            let expected_world = wagon_pos + wagon_rot * local_foot_on_deck;
            // Simulate slight animation jitter on animated foot relative to deck; latch keeps exact local point!
            let anim_foot = expected_world + Vec3::new(0.01 * (t * 6.0).sin(), 0.0, 0.0);
            let ground = ResolvedFootGround {
                contact_z: expected_world.z - 0.025,
                normal: Vec3::Z,
                is_stair_step: false,
                hit_entity: Some(wagon_handle),
                entity_transform: Some(wagon_tf),
                material_hash: 0,
            };
            let (world_target, _) = latch.update(anim_foot, Some(ground), 1.0, None);
            let local_now = wagon_rot.inverse() * (world_target - wagon_pos);
            let drift = local_now.distance(local_foot_on_deck);
            max_local_drift = max_local_drift.max(drift);
        }
        assert!(
            max_local_drift < 1e-5,
            "expected 0.000 m sliding on 15 m/s moving wagon, got {max_local_drift:.6} m"
        );
    }

    #[test]
    fn dual_heel_ball_stair_probing_decouples_20cm_step_and_never_rejects_nose() {
        // 20 cm stair tread: heel on lower step (z = 0.00), ball on upper step (z = 0.20) with steep nose normal!
        let heel = WorldProbeHit {
            position: [0.0, 0.02, 0.00],
            normal: [0.0, 0.0, 1.0],
            distance: 0.55,
            hit_entity: None,
            entity_kind: ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 1,
        };
        let ball_on_nose = WorldProbeHit {
            position: [0.0, -0.15, 0.20],
            // Steep 70-degree stair nose normal that would normally fail 45-deg slope filter!
            normal: [0.0, -0.94, 0.34],
            distance: 0.35,
            hit_entity: None,
            entity_kind: ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 1,
        };
        let resolved =
            resolve_dual_foot_probe(Some(heel), Some(ball_on_nose), MAX_WALKABLE_SLOPE_DEG)
                .expect("must resolve stair hit");
        assert!(resolved.is_stair_step);
        assert!((resolved.contact_z - 0.20).abs() < 1e-6);
        assert!(
            (resolved.normal - Vec3::Z).length() < 1e-5,
            "stair nose normal must decouple to horizontal (0,0,1), got {:?}",
            resolved.normal
        );
    }

    #[test]
    fn pelvis_spring_ankle_clamp_and_hard_anti_clip_pushback_invariants() {
        // Pelvis spring converges smoothly at omega_n = 18 rad/s.
        let mut spring = PelvisDropSpring::default();
        for _ in 0..45 {
            spring.step(-0.18, 1.0 / 60.0);
        }
        assert!((spring.offset_z - (-0.18)).abs() < 0.003);

        // Ankle clamp strictly respects 35 deg pitch and 25 deg roll on 60 deg slope.
        let steep_pitch_n = Vec3::new(0.0, 60.0f32.to_radians().sin(), 60.0f32.to_radians().cos());
        let q_pitch = clamp_ankle_tilt_quat(Quat::IDENTITY, steep_pitch_n);
        let (p, r, _) = q_pitch.to_euler(EulerRot::XYZ);
        assert!(p.abs().to_degrees() <= MAX_ANKLE_PITCH_DEG + 0.1);
        assert!(r.abs().to_degrees() <= MAX_ANKLE_ROLL_DEG + 0.1);

        let steep_roll_n = Vec3::new(60.0f32.to_radians().sin(), 0.0, 60.0f32.to_radians().cos());
        let q_roll = clamp_ankle_tilt_quat(Quat::IDENTITY, steep_roll_n);
        let (p2, r2, _) = q_roll.to_euler(EulerRot::XYZ);
        assert!(p2.abs().to_degrees() <= MAX_ANKLE_PITCH_DEG + 0.1);
        assert!(r2.abs().to_degrees() <= MAX_ANKLE_ROLL_DEG + 0.1);

        // Anti-clip pushback: zero when d_pen <= 0, exact when 0 < d_pen <= 0.35, capped at 0.35.
        assert_eq!(compute_anti_clip_pushback_m(0.10, 0.0, 0.025), 0.0);
        assert_eq!(compute_anti_clip_pushback_m(0.025, 0.0, 0.025), 0.0);
        assert!((compute_anti_clip_pushback_m(-0.05, 0.0, 0.025) - 0.075).abs() < 1e-6);
        assert!((compute_anti_clip_pushback_m(-0.90, 0.0, 0.025) - 0.35).abs() < 1e-6);
    }

    #[test]
    fn paired_slope_placement_contour_aligns_free_yaw_and_splits_fixed_yaw() {
        // 12 degree slope tilting down along +X (`normal = [sin(12), 0, cos(12)]`).
        let rad = 12.0f32.to_radians();
        let normal = Vec3::new(rad.sin(), 0.0, rad.cos());

        // Free yaw -> contour aligned along ±Y (dot with slope gradient == 0)!
        let free = solve_paired_slope_placement(
            Vec3::new(0.0, 0.0, 1.0),
            normal,
            0.90,
            1.10,
            0.60,
            true,
            0.2,
        );
        assert!(free.contour_aligned);
        let axis = Vec3::from_array(free.pos_b) - Vec3::from_array(free.pos_a);
        assert!(
            axis.x.abs() < 1e-4,
            "contour-aligned pair must lie perpendicular to X slope gradient, got {axis:?}"
        );

        // Fixed yaw on steep elevation gap (ground_z_a = 0.80, ground_z_b = 1.20 -> 40cm diff):
        // Splits ±10 cm max across partners!
        let fixed = solve_paired_slope_placement(
            Vec3::new(0.0, 0.0, 1.0),
            normal,
            0.80,
            1.20,
            0.60,
            false,
            std::f32::consts::FRAC_PI_2,
        );
        assert!(!fixed.contour_aligned);
        assert!((fixed.shared_ref_z - 1.0).abs() < 1e-5);
        assert!((fixed.z_adjustment_a_m - 0.10).abs() < 1e-5);
        assert!((fixed.z_adjustment_b_m + 0.10).abs() < 1e-5);
    }

    #[test]
    fn canonical_foot_support_keeps_the_low_end_tangent_without_latch_drift() {
        let skel = SkeletonMetrics::preset_average();
        let mut actor = make_actor(EntityHandle::new(1, 1), TransformPod::IDENTITY, skel);
        let bones = default_biped_bones(actor.root, skel);
        let heel = skel.heel_offset_mm as f32 / 1000.0;
        let toe_down = Quat::from_rotation_x(0.19);
        let heel_down = Quat::from_rotation_x(-0.19);
        for normal in [Vec3::Z, Vec3::new(0.28, 0.07, 1.0).normalize()] {
            actor.ground_normal = normal.to_array();
            let mut state = ActorGroundingState::default();
            for _ in 0..8 {
                let sol = state.solve_with_foot_rotations(
                    &actor, &bones, PostureState::Standing, Some((1.0, 1.0)), None, None,
                    1.0 / 60.0, [Some(toe_down), Some(heel_down)],
                );
                for (id, target, q) in [
                    (SKEL_L_FOOT, sol.left_foot_target.unwrap().0, toe_down),
                    (SKEL_R_FOOT, sol.right_foot_target.unwrap().0, heel_down),
                ] {
                    let ankle = bones.iter().find(|b| b.0 == id).unwrap().1.position_vec3();
                    let target = Vec3::from_array(target);
                    assert_eq!(target.truncate(), ankle.truncate());
                    let plane = Vec3::new(ankle.x, ankle.y, 0.0);
                    let foot = crate::body_proxy::foot_capsule(target, q, heel);
                    let gap = |p| normal.dot(Vec3::from_array(p) - plane) - foot.radius;
                    assert!(gap(foot.start).min(gap(foot.end)).abs() < 1e-6);
                }
            }
        }
    }

    #[test]
    fn canonical_foot_support_respects_kneeling_and_missing_rotation() {
        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(EntityHandle::new(1, 1), TransformPod::IDENTITY, skel);
        let bones = default_biped_bones(actor.root, skel);
        let solve = |posture, feet| {
            ActorGroundingState::default().solve_with_foot_rotations(
                &actor, &bones, posture, Some((0.0, 0.0)), None, None, 1.0 / 60.0, feet,
            )
        };
        let feet = [Some(Quat::from_rotation_x(0.19)), None];
        let standing = solve(PostureState::Standing, feet);
        assert!(standing.left_anti_clip_pushback_m > 0.0);
        let baseline = solve(PostureState::Standing, [None; 2]);
        assert_eq!(standing.right_foot_hold, baseline.right_foot_hold);
        let kneeling = solve(PostureState::Kneeling, feet);
        let baseline = solve(PostureState::Kneeling, [None; 2]);
        assert_eq!(kneeling.left_foot_hold, baseline.left_foot_hold);
    }

    #[test]
    fn actor_grounding_state_solves_uneven_step_and_cloth_reset_threshold() {
        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(EntityHandle::new(1, 1), TransformPod::IDENTITY, skel);
        let bones = default_biped_bones(actor.root, skel);
        let probes = build_foot_ground_probes(&actor, &bones, &[actor.handle]);
        assert_eq!(probes.len(), 4);
        assert!(probes.iter().all(|p| p.mask == WorldProbeMask::GROUND_DEFAULT));

        let hit_low = WorldProbeHit {
            position: [0.1, 0.0, -0.15],
            normal: [0.0, 0.0, 1.0],
            distance: 0.70,
            hit_entity: None,
            entity_kind: ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 0,
        };
        let hit_high = WorldProbeHit {
            position: [-0.1, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            distance: 0.55,
            hit_entity: None,
            entity_kind: ProbeEntityKind::StaticWorld,
            entity_transform: None,
            material_hash: 0,
        };
        let mut state = ActorGroundingState::default();
        let mut last = None;
        for _ in 0..30 {
            last = Some(state.solve(
                &actor,
                &bones,
                PostureState::Standing,
                Some((1.0, 1.0)),
                Some(&[Some(hit_low), Some(hit_low), Some(hit_high), Some(hit_high)]),
                None,
                1.0 / 60.0,
            ));
        }
        let sol = last.unwrap();
        assert!(sol.pelvis_delta_world[2] < -0.05, "pelvis must drop toward lower step");
        assert!(sol.left_foot_target.is_some());
        assert!(sol.right_foot_target.is_some());

        assert!(!root_snap_needs_cloth_reset(Some(Vec3::ZERO), Vec3::new(0.10, 0.0, 0.0)));
        assert!(root_snap_needs_cloth_reset(Some(Vec3::ZERO), Vec3::new(0.15, 0.0, 0.0)));
        let _ = (SKEL_L_FOOT, SKEL_R_FOOT);
    }

    #[test]
    fn floss_hip_sway_keeps_both_feet_locked_and_stationary_within_1mm() {
        // Exact `backlot_floss_initiator.bclip` kinematics:
        // 96 frames @ 60 fps = 1.600s loop, rest-relative SKEL_Pelvis sway +/-0.11m X
        // + -0.022m Z bounce + 12 deg thigh counter-sway & rhythmic knee bend.
        let frames = 96usize;
        let fps = 60u16;
        let mut pelvis_t = Vec::with_capacity(frames);
        let mut pelvis_r = Vec::with_capacity(frames);
        let mut l_thigh_r = Vec::with_capacity(frames);
        let mut l_calf_r = Vec::with_capacity(frames);
        let mut r_thigh_r = Vec::with_capacity(frames);
        let mut r_calf_r = Vec::with_capacity(frames);

        for f in 0..frames {
            let u = f as f32 / frames as f32;
            let w2 = 2.0 * std::f32::consts::TAU * u;
            let w4 = 4.0 * std::f32::consts::TAU * u;
            let swing = w2.cos();
            let bounce = 0.5 * (1.0 - w4.cos());

            pelvis_t.push([0.11 * swing, 0.0, -0.022 * bounce]);
            let pelv_y = Quat::from_rotation_y((-10.0f32 * swing).to_radians());
            let pelv_z = Quat::from_rotation_z((-12.0f32 * swing).to_radians());
            pelvis_r.push((pelv_z * pelv_y).normalize().to_array());

            let knee_bend = 14.0f32 + 10.0 * bounce;
            let thigh_q = (Quat::from_rotation_y((12.0f32 * swing).to_radians())
                * Quat::from_rotation_x((-0.55 * knee_bend).to_radians()))
            .normalize()
            .to_array();
            let calf_q = Quat::from_rotation_x(knee_bend.to_radians()).to_array();
            l_thigh_r.push(thigh_q);
            l_calf_r.push(calf_q);
            r_thigh_r.push(thigh_q);
            r_calf_r.push(calf_q);
        }

        let floss_clip = Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps,
                bone_count: 5,
                frame_count: frames as u32,
                marker_count: 0,
                reserved: 0,
                duration_ms: 1600,
                clip_id_hash: 0xF105_5DA0_C11B_0005,
            },
            tracks: vec![
                BclipTrack {
                    bone_id: SKEL_PELVIS,
                    translations: Some(pelvis_t),
                    rotations: Some(pelvis_r),
                },
                BclipTrack {
                    bone_id: SKEL_L_THIGH,
                    translations: None,
                    rotations: Some(l_thigh_r),
                },
                BclipTrack {
                    bone_id: SKEL_L_CALF,
                    translations: None,
                    rotations: Some(l_calf_r),
                },
                BclipTrack {
                    bone_id: SKEL_R_THIGH,
                    translations: None,
                    rotations: Some(r_thigh_r),
                },
                BclipTrack {
                    bone_id: SKEL_R_CALF,
                    translations: None,
                    rotations: Some(r_calf_r),
                },
            ],
            root_motion: None,
            markers: Vec::new(),
        };

        let skel = SkeletonMetrics::preset_average();
        let curve = extract_foot_lock_curve(&floss_clip, skel, Some(PostureState::Standing));
        assert!(curve.posture_eligible, "Floss clip must be posture-eligible");

        let dt = 1.0 / f32::from(fps);
        let duration = floss_clip.duration_sec();
        for f in 0..frames {
            let t = (f as f32 / frames as f32) * duration;
            let (al, ar) = curve.sample(t, true);
            assert!(
                al >= 0.90 && ar >= 0.90,
                "Floss frame {f} must stay locked (alpha_l={al:.4}, alpha_r={ar:.4})"
            );
        }

        // Verify ActorGroundingState::solve holds BOTH latched foot targets stationary within < 1 mm XY
        // even when `foot_probes` is `None` (using root ground Z fallback with zero frame dropouts)!
        let actor = make_actor(EntityHandle::new(7, 1), TransformPod::IDENTITY, skel);
        let rest_pelvis_z = skel.pelvis_height_mm as f32 / 1000.0;
        let mut state = ActorGroundingState::default();
        let mut first_l_xy: Option<(f32, f32)> = None;
        let mut first_r_xy: Option<(f32, f32)> = None;
        let mut max_raw_fk_sway_x = 0.0f32;
        let mut raw_l_x0: Option<f32> = None;

        for f in 0..frames {
            let t = (f as f32 / frames as f32) * duration;
            let mut sampled = floss_clip.sample_with_looping(t, true);
            for ov in &mut sampled.bone_poses {
                if ov.bone_id == SKEL_PELVIS {
                    if let Some(tr) = ov.local_translation {
                        if tr[2].abs() < 0.45 {
                            ov.local_translation = Some([tr[0], tr[1], rest_pelvis_z + tr[2]]);
                        }
                    }
                }
            }
            let bones =
                solve_fk_world_bones_layered(actor.root, skel, &[(&sampled.bone_poses, false, 1.0)]);
            if let Some(lf) = bones
                .iter()
                .find_map(|&(id, tf)| (id == SKEL_L_FOOT).then_some(tf.position[0]))
            {
                let x0 = *raw_l_x0.get_or_insert(lf);
                max_raw_fk_sway_x = max_raw_fk_sway_x.max((lf - x0).abs());
            }

            let alphas = curve.sample(t, true);
            let sol = state.solve(
                &actor,
                &bones,
                PostureState::Standing,
                Some(alphas),
                None,
                None,
                dt,
            );
            let (lt, _, lw) = sol
                .left_foot_target
                .expect("left foot target must remain emitted on every frame");
            let (rt, _, rw) = sol
                .right_foot_target
                .expect("right foot target must remain emitted on every frame");
            assert!(lw >= 0.90 && rw >= 0.90);

            let (lx0, ly0) = *first_l_xy.get_or_insert((lt[0], lt[1]));
            let (rx0, ry0) = *first_r_xy.get_or_insert((rt[0], rt[1]));
            let drift_l = (lt[0] - lx0).hypot(lt[1] - ly0);
            let drift_r = (rt[0] - rx0).hypot(rt[1] - ry0);
            assert!(
                drift_l < 0.001,
                "frame {f}: latched left foot XY drifted {:.4} m (>= 1 mm)",
                drift_l
            );
            assert!(
                drift_r < 0.001,
                "frame {f}: latched right foot XY drifted {:.4} m (>= 1 mm)",
                drift_r
            );
        }
        assert!(
            max_raw_fk_sway_x > 0.05,
            "sanity check: raw un-pinned FK clip should have noticeable lateral sway, got {max_raw_fk_sway_x:.4} m"
        );
    }

    #[test]
    fn real_floss_bclip_has_contralateral_opposition_shoulder_width_stance_and_full_foot_lock() {
        use std::path::Path;

        use backlot_bridge::bones::{
            BIPED_V1_PARENTS, SKEL_HEAD, SKEL_L_HAND, SKEL_L_UPPER_ARM, SKEL_R_HAND,
            SKEL_R_UPPER_ARM,
        };

        let clip_path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../../showcase/phase1-pocs/floss-emote/packs/backlot.poc.floss/clips/backlot_floss_initiator.bclip",
        );
        let bclip = Bclip::load_from_file(&clip_path)
            .unwrap_or_else(|e| panic!("failed to load {}: {e}", clip_path.display()));

        assert_eq!(bclip.header.fps, 60);
        assert_eq!(bclip.header.frame_count, 96);
        assert_eq!(bclip.header.duration_ms, 1600);
        assert_eq!(bclip.header.clip_id_hash, 0xF105_5DA0_C11B_0005);
        assert!(bclip.header.flags.contains(BclipFlags::LOOPING));
        assert_eq!(bclip.tracks.len(), 21, "expected all 21 non-root canonical bones");
        assert!(
            bclip.tracks.iter().all(|t| t.bone_id != SKEL_ROOT),
            "SKEL_ROOT must be omitted so Arthur keeps gameplay facing"
        );

        // Canonical Backlot z_up_rh rest T-pose (+X = Left, -X = Right, -Y = Forward, +Z = Up).
        let rest_obj_pos: [Vec3; 22] = [
            Vec3::new(0.0, 0.0, 0.0),       // 0:  SKEL_ROOT
            Vec3::new(0.0, 0.0, 0.95),      // 1:  SKEL_Pelvis
            Vec3::new(0.0, 0.0, 1.07),      // 2:  SKEL_Spine0
            Vec3::new(0.0, 0.0, 1.18),      // 3:  SKEL_Spine1
            Vec3::new(0.0, 0.0, 1.29),      // 4:  SKEL_Spine2
            Vec3::new(0.0, 0.0, 1.46),      // 5:  SKEL_Spine3
            Vec3::new(0.0, 0.0, 1.54),      // 6:  SKEL_Neck_1
            Vec3::new(0.0, 0.0, 1.65),      // 7:  SKEL_Head
            Vec3::new(0.07, 0.0, 1.45),     // 8:  SKEL_L_Clavicle
            Vec3::new(0.20, 0.0, 1.46),     // 9:  SKEL_L_UpperArm
            Vec3::new(0.53, 0.0, 1.46),     // 10: SKEL_L_Forearm
            Vec3::new(0.84, 0.0, 1.46),     // 11: SKEL_L_Hand
            Vec3::new(-0.07, 0.0, 1.45),    // 12: SKEL_R_Clavicle
            Vec3::new(-0.20, 0.0, 1.46),    // 13: SKEL_R_UpperArm
            Vec3::new(-0.53, 0.0, 1.46),    // 14: SKEL_R_Forearm
            Vec3::new(-0.84, 0.0, 1.46),    // 15: SKEL_R_Hand
            Vec3::new(0.095, 0.0, 0.93),    // 16: SKEL_L_Thigh
            Vec3::new(0.095, 0.0, 0.465),   // 17: SKEL_L_Calf
            Vec3::new(0.095, 0.0, 0.025),   // 18: SKEL_L_Foot
            Vec3::new(-0.095, 0.0, 0.93),   // 19: SKEL_R_Thigh
            Vec3::new(-0.095, 0.0, 0.465),  // 20: SKEL_R_Calf
            Vec3::new(-0.095, 0.0, 0.025),  // 21: SKEL_R_Foot
        ];
        let idx_of = |bid: u16| -> usize {
            BIPED_V1_PARENTS
                .iter()
                .position(|&(id, _)| id == bid)
                .expect("canonical bone id")
        };

        let frames = bclip.header.frame_count as usize;
        let duration = bclip.duration_sec();
        let mut peak_pos_frames = 0usize;
        let mut peak_neg_frames = 0usize;
        let mut foot_spread_sum = 0.0f32;
        let mut min_foot_spread = f32::INFINITY;
        let mut first_l_foot_xy: Option<(f32, f32)> = None;
        let mut first_r_foot_xy: Option<(f32, f32)> = None;
        let mut max_pure_fk_foot_drift = 0.0f32;

        for f in 0..frames {
            let t = (f as f32 / frames as f32) * duration;
            let sampled = bclip.sample_with_looping(t, true);

            let mut obj_pos = [Vec3::ZERO; 22];
            let mut obj_rot = [Quat::IDENTITY; 22];

            for i in 0..22 {
                let (bid, parent_id) = BIPED_V1_PARENTS[i];
                let ov = sampled.bone_poses.iter().find(|o| o.bone_id == bid);

                // Real exported .bclip is authored directly in Backlot canonical z_up_rh
                // (+X = Left, -Y = Forward, +Z = Up) — use rotations and translations directly.
                let delta_q = ov
                    .and_then(|o| o.local_rotation)
                    .map(|q| Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize())
                    .unwrap_or(Quat::IDENTITY);
                let delta_t = ov
                    .and_then(|o| o.local_translation)
                    .map(|v| Vec3::new(v[0], v[1], v[2]))
                    .unwrap_or(Vec3::ZERO);

                match parent_id.map(&idx_of) {
                    Some(pi) => {
                        let local_rest = rest_obj_pos[i] - rest_obj_pos[pi];
                        obj_pos[i] = obj_pos[pi] + obj_rot[pi] * (local_rest + delta_t);
                        obj_rot[i] = (obj_rot[pi] * delta_q).normalize();
                    }
                    None => {
                        obj_pos[i] = rest_obj_pos[i] + delta_t;
                        obj_rot[i] = delta_q;
                    }
                }
            }

            let pelvis = obj_pos[idx_of(SKEL_PELVIS)];
            let l_sh = obj_pos[idx_of(SKEL_L_UPPER_ARM)];
            let r_sh = obj_pos[idx_of(SKEL_R_UPPER_ARM)];
            let l_hand = obj_pos[idx_of(SKEL_L_HAND)];
            let r_hand = obj_pos[idx_of(SKEL_R_HAND)];
            let l_foot = obj_pos[idx_of(SKEL_L_FOOT)];
            let r_foot = obj_pos[idx_of(SKEL_R_FOOT)];
            let l_foot_rot = obj_rot[idx_of(SKEL_L_FOOT)];
            let r_foot_rot = obj_rot[idx_of(SKEL_R_FOOT)];
            let head_rot = obj_rot[idx_of(SKEL_HEAD)];
            let spine3_rot = obj_rot[idx_of(SKEL_SPINE3)];

            // 1) Contralateral hip-vs-arm opposition at BOTH peak left and peak right pushes!
            if pelvis.x.abs() > 0.10 {
                if pelvis.x > 0.10 {
                    peak_pos_frames += 1;
                } else {
                    peak_neg_frames += 1;
                }
                let mean_arm_rel_pelvis_x = 0.5 * (l_hand.x + r_hand.x) - pelvis.x;
                assert!(
                    pelvis.x * mean_arm_rel_pelvis_x < -0.02,
                    "frame {f}: arms must whip STRICTLY opposite pelvis push! pelvis.x={:.4}, mean_arm_rel_pelvis_x={:.4} (l_hand.x={:.4}, r_hand.x={:.4})",
                    pelvis.x,
                    mean_arm_rel_pelvis_x,
                    l_hand.x,
                    r_hand.x
                );
            }

            // Arms must hang clearly below shoulder height throughout the entire loop.
            assert!(
                l_hand.z < l_sh.z && r_hand.z < r_sh.z,
                "frame {f}: arms must hang below shoulders (l_hand.z={:.3} vs {:.3}, r_hand.z={:.3} vs {:.3})",
                l_hand.z,
                l_sh.z,
                r_hand.z,
                r_sh.z
            );

            // 2) Wide shoulder-width foot spread, pure-FK stance stability, flush boots, & torso/head isolation!
            let spread_xy = (l_foot.x - r_foot.x).hypot(l_foot.y - r_foot.y);
            foot_spread_sum += spread_xy;
            min_foot_spread = min_foot_spread.min(spread_xy);
            let (lx0, ly0) = *first_l_foot_xy.get_or_insert((l_foot.x, l_foot.y));
            let (rx0, ry0) = *first_r_foot_xy.get_or_insert((r_foot.x, r_foot.y));
            max_pure_fk_foot_drift = max_pure_fk_foot_drift
                .max((l_foot.x - lx0).hypot(l_foot.y - ly0))
                .max((r_foot.x - rx0).hypot(r_foot.y - ry0));
            assert!(
                l_foot.x > 0.15 && r_foot.x < -0.15,
                "frame {f}: feet must stay spread wide on opposite sides (l_foot.x={:.3}, r_foot.x={:.3})",
                l_foot.x,
                r_foot.x
            );
            assert!(
                (l_foot_rot * Vec3::Z).z > 0.98 && (r_foot_rot * Vec3::Z).z > 0.98,
                "frame {f}: boot soles must remain nearly flush with ground in pure FK (l={:.4}, r={:.4})",
                (l_foot_rot * Vec3::Z).z,
                (r_foot_rot * Vec3::Z).z
            );
            assert!(
                (head_rot * Vec3::Z).z > 0.98 && (spine3_rot * Vec3::Z).z > 0.85,
                "frame {f}: torso/head must stay upright & head isolated level while hips whip underneath (head={:.4}, spine3={:.4})",
                (head_rot * Vec3::Z).z,
                (spine3_rot * Vec3::Z).z
            );
        }

        // Loop seam continuity: Frame 95 -> Frame 0 across all 21 tracks must be smooth with zero snap.
        for track in &bclip.tracks {
            if let Some(ts) = &track.translations {
                let d = Vec3::from_array(ts[frames - 1]).distance(Vec3::from_array(ts[0]));
                assert!(
                    d < 0.015,
                    "bone {} loop seam translation jump {:.4} m too large",
                    track.bone_id,
                    d
                );
            }
            if let Some(qs) = &track.rotations {
                let q0 = Quat::from_array(qs[0]).normalize();
                let q_last = Quat::from_array(qs[frames - 1]).normalize();
                assert!(
                    q0.dot(q_last) > 0.0,
                    "bone {} loop seam must stay in same quaternion hemisphere",
                    track.bone_id
                );
                let step_deg = q0.angle_between(q_last).to_degrees();
                assert!(
                    step_deg < 10.0,
                    "bone {} loop seam rotation jump {:.2} deg too large",
                    track.bone_id,
                    step_deg
                );
            }
        }

        assert!(
            max_pure_fk_foot_drift < 0.04,
            "pure-FK pelvis-compensated feet should drift < 4 cm across +/-14 cm hip whip, got {max_pure_fk_foot_drift:.4} m"
        );

        assert!(
            peak_pos_frames >= 10 && peak_neg_frames >= 10,
            "expected substantial peak left ({peak_pos_frames}) and peak right ({peak_neg_frames}) hip push frames"
        );
        let mean_foot_spread = foot_spread_sum / frames as f32;
        assert!(
            (0.36..=0.56).contains(&mean_foot_spread),
            "mean shoulder-width foot spread must be in [0.36, 0.56] m, got {mean_foot_spread:.4} m (min={min_foot_spread:.4} m)"
        );
        assert!(
            min_foot_spread >= 0.36,
            "minimum foot spread across loop must be >= 0.36 m, got {min_foot_spread:.4} m"
        );

        // 3) Auto foot-lock curve extraction on the real .bclip!
        let skel = SkeletonMetrics::preset_average();
        let curve = extract_foot_lock_curve(&bclip, skel, Some(PostureState::Standing));
        assert!(
            curve.posture_eligible,
            "real Floss .bclip must be posture-eligible for auto foot-lock"
        );
        for f in 0..frames {
            let t = (f as f32 / frames as f32) * duration;
            let (al, ar) = curve.sample(t, true);
            assert!(
                al >= 0.90 && ar >= 0.90,
                "real Floss .bclip frame {f} must stay foot-locked >= 0.90 (alpha_l={al:.4}, alpha_r={ar:.4})"
            );
        }
    }

    #[test]
    fn live_rdr2_arthur_pelvis_height_root_floss_grounding_preserves_stance_and_zero_pelvis_drop() {
        // Model live RDR2 Arthur (`ped=64514`):
        // - `actor.root.position` sits at ground/ankle height `[-130.31, -20.94, 95.33]`
        // - `SKEL_ROOT` from RAGE `m_ObjectTransforms` sits at pelvis height `z = 96.26`
        //   (`+0.93 m` above `actor.root.z`), rotated 180 deg relative to `actor.root`, and sways
        //   laterally `+/-0.14 m` every frame with Floss hips.
        // - `SKEL_L_Foot` and `SKEL_R_Foot` are already in world space at `z = 95.33`, `0.60 m` apart.
        // - Flat ground probes hit `z = 95.25` with `heel_m = 0.08` (`95.25 + 0.08 = 95.33`).
        let root_pos = Vec3::new(-130.31, -20.94, 95.33);
        let root_rot = Quat::from_rotation_z(0.65);
        let skel = SkeletonMetrics::from_measurements_mm(950, 1460, 1780, 450, 440, 80);
        let actor = make_actor(
            EntityHandle::new(64514, 1),
            TransformPod::from_glam(root_pos, root_rot),
            skel,
        );

        let flat_hit = |world_xy: Vec3, z: f32| {
            Some(WorldProbeHit {
                position: [world_xy.x, world_xy.y, z],
                normal: [0.0, 0.0, 1.0],
                distance: 0.63,
                hit_entity: None,
                entity_kind: ProbeEntityKind::StaticWorld,
                entity_transform: None,
                material_hash: 1,
            })
        };

        let mut state = ActorGroundingState::default();
        let dt = 1.0 / 60.0;
        let frames = 96usize;
        let mut first_l_xy: Option<(f32, f32)> = None;
        let mut first_r_xy: Option<(f32, f32)> = None;

        for f in 0..frames {
            let phase = (f as f32 / frames as f32) * 2.0 * std::f32::consts::TAU;
            let hip_sway_x = 0.14 * phase.sin();
            let foot_wobble_x = 0.025 * phase.sin();

            let lf_world = root_pos + root_rot * Vec3::new(0.30 + foot_wobble_x, 0.0, 0.0);
            let rf_world = root_pos + root_rot * Vec3::new(-0.30 + foot_wobble_x, 0.0, 0.0);
            let skel_root_rot = (root_rot * Quat::from_rotation_z(std::f32::consts::PI)).normalize();

            let bones = vec![
                (
                    SKEL_ROOT,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x, -0.006, 0.93),
                        skel_root_rot,
                    ),
                ),
                (
                    SKEL_PELVIS,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x, 0.0, 0.93),
                        root_rot,
                    ),
                ),
                (
                    SKEL_SPINE3,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x * 0.2, 0.0, 1.44),
                        root_rot,
                    ),
                ),
                (
                    SKEL_L_THIGH,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x + 0.095, 0.0, 0.91),
                        root_rot,
                    ),
                ),
                (
                    SKEL_R_THIGH,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x - 0.095, 0.0, 0.91),
                        root_rot,
                    ),
                ),
                (
                    SKEL_L_CALF,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x * 0.4 + 0.20, -0.04, 0.48),
                        root_rot,
                    ),
                ),
                (
                    SKEL_R_CALF,
                    TransformPod::from_glam(
                        root_pos + root_rot * Vec3::new(hip_sway_x * 0.4 - 0.20, -0.04, 0.48),
                        root_rot,
                    ),
                ),
                (SKEL_L_FOOT, TransformPod::from_glam(lf_world, root_rot)),
                (SKEL_R_FOOT, TransformPod::from_glam(rf_world, root_rot)),
            ];

            let probes = [
                flat_hit(lf_world, 95.25),
                flat_hit(lf_world, 95.25),
                flat_hit(rf_world, 95.25),
                flat_hit(rf_world, 95.25),
            ];

            let sol = state.solve(
                &actor,
                &bones,
                PostureState::Standing,
                Some((1.0, 1.0)),
                Some(&probes),
                None,
                dt,
            );
            let (lt, _, lw) = sol
                .left_foot_target
                .expect("left foot target must be emitted");
            let (rt, _, rw) = sol
                .right_foot_target
                .expect("right foot target must be emitted");
            assert!(lw >= 0.99 && rw >= 0.99);

            // 1) Feet stay >= 0.55 m apart and NEVER swap Left/Right!
            let lt_v = Vec3::from_array(lt);
            let rt_v = Vec3::from_array(rt);
            let sep_xy = (lt_v - rt_v).truncate().length();
            assert!(
                sep_xy >= 0.55,
                "frame {f}: feet pinched together ({sep_xy:.4} m < 0.55 m)"
            );
            let lr_signed = (lt_v - rt_v).dot(root_rot * Vec3::X);
            assert!(
                lr_signed >= 0.55,
                "frame {f}: Left/Right foot orientation corrupted (lr_signed={lr_signed:.4} m)"
            );

            // 2) Foot targets stay flush at 95.33 +/- 0.01 m (never sunk underground!).
            assert!(
                (lt[2] - 95.33).abs() <= 0.01 && (rt[2] - 95.33).abs() <= 0.01,
                "frame {f}: foot targets must stay flush at 95.33 +/- 0.01 m, got L={:.4}, R={:.4}",
                lt[2],
                rt[2]
            );

            // 3) Horizontal foot drift across the entire +/-0.14 m hip sway is < 2 mm.
            let (lx0, ly0) = *first_l_xy.get_or_insert((lt[0], lt[1]));
            let (rx0, ry0) = *first_r_xy.get_or_insert((rt[0], rt[1]));
            let drift_l = (lt[0] - lx0).hypot(lt[1] - ly0);
            let drift_r = (rt[0] - rx0).hypot(rt[1] - ry0);
            assert!(
                drift_l < 0.002 && drift_r < 0.002,
                "frame {f}: foot horizontal drift exceeded 2 mm (L={drift_l:.5} m, R={drift_r:.5} m)"
            );

            // 4) Pelvis drop stays exact 0.0 on flat ground (no spurious heel_m drop!).
            assert_eq!(
                sol.pelvis_delta_world[2], 0.0,
                "frame {f}: flat ground must produce 0.0 pelvis drop, got {:.5} m",
                sol.pelvis_delta_world[2]
            );
        }

        // Bonus check: stepping Left foot down 15 cm below flat ground (95.10 vs 95.25) DOES drop pelvis!
        let lf_world = root_pos + root_rot * Vec3::new(0.30, 0.0, 0.0);
        let rf_world = root_pos + root_rot * Vec3::new(-0.30, 0.0, 0.0);
        let bones = vec![
            (
                SKEL_ROOT,
                TransformPod::from_glam(
                    root_pos + root_rot * Vec3::new(0.0, 0.0, 0.93),
                    (root_rot * Quat::from_rotation_z(std::f32::consts::PI)).normalize(),
                ),
            ),
            (
                SKEL_PELVIS,
                TransformPod::from_glam(root_pos + root_rot * Vec3::new(0.0, 0.0, 0.93), root_rot),
            ),
            (
                SKEL_L_THIGH,
                TransformPod::from_glam(root_pos + root_rot * Vec3::new(0.095, 0.0, 0.91), root_rot),
            ),
            (
                SKEL_R_THIGH,
                TransformPod::from_glam(root_pos + root_rot * Vec3::new(-0.095, 0.0, 0.91), root_rot),
            ),
            (SKEL_L_FOOT, TransformPod::from_glam(lf_world, root_rot)),
            (SKEL_R_FOOT, TransformPod::from_glam(rf_world, root_rot)),
        ];
        let step_probes = [
            flat_hit(lf_world, 95.10),
            flat_hit(lf_world, 95.10),
            flat_hit(rf_world, 95.25),
            flat_hit(rf_world, 95.25),
        ];
        let mut last_step = None;
        for _ in 0..30 {
            last_step = Some(state.solve(
                &actor,
                &bones,
                PostureState::Standing,
                Some((1.0, 1.0)),
                Some(&step_probes),
                None,
                dt,
            ));
        }
        assert!(
            last_step.unwrap().pelvis_delta_world[2] < -0.05,
            "genuine 15 cm step-down on live RDR2 actor must still drop pelvis"
        );

        // Explicit `ActorStateFlags::BONES_LIVE_WORLD_SPACE` fast path:
        // Even on a tiny 0.30 m quadruped / crouched character whose `SKEL_ROOT` is at ground
        // height (`z = root.z + 0.04 <= 0.30 * pelvis_h`), horizontally offset (`+0.12 m`), and
        // rotated, live world-space provenance bypasses `bone_reanchor` unconditionally with zero
        // thresholds and preserves exact world foot positions.
        let tiny_root_pos = Vec3::new(12.5, -4.2, 2.00);
        let tiny_root_rot = Quat::from_rotation_z(-0.45);
        let tiny_skel = SkeletonMetrics::from_measurements_mm(300, 420, 520, 150, 150, 20);
        let mut tiny_actor = make_actor(
            EntityHandle::new(777, 1),
            TransformPod::from_glam(tiny_root_pos, tiny_root_rot),
            tiny_skel,
        );
        tiny_actor.flags = ActorStateFlags::BONES_LIVE_WORLD_SPACE;

        let tiny_lf_world = tiny_root_pos + tiny_root_rot * Vec3::new(0.11, 0.0, 0.02);
        let tiny_rf_world = tiny_root_pos + tiny_root_rot * Vec3::new(-0.11, 0.0, 0.02);
        let tiny_bones = vec![
            (
                SKEL_ROOT,
                TransformPod::from_glam(
                    tiny_root_pos + tiny_root_rot * Vec3::new(0.12, 0.03, 0.04),
                    tiny_root_rot,
                ),
            ),
            (
                SKEL_PELVIS,
                TransformPod::from_glam(
                    tiny_root_pos + tiny_root_rot * Vec3::new(0.0, 0.0, 0.30),
                    tiny_root_rot,
                ),
            ),
            (
                SKEL_L_THIGH,
                TransformPod::from_glam(
                    tiny_root_pos + tiny_root_rot * Vec3::new(0.06, 0.0, 0.29),
                    tiny_root_rot,
                ),
            ),
            (
                SKEL_R_THIGH,
                TransformPod::from_glam(
                    tiny_root_pos + tiny_root_rot * Vec3::new(-0.06, 0.0, 0.29),
                    tiny_root_rot,
                ),
            ),
            (SKEL_L_FOOT, TransformPod::from_glam(tiny_lf_world, tiny_root_rot)),
            (SKEL_R_FOOT, TransformPod::from_glam(tiny_rf_world, tiny_root_rot)),
        ];
        let tiny_flat_probes = [
            flat_hit(tiny_lf_world, 2.00),
            flat_hit(tiny_lf_world, 2.00),
            flat_hit(tiny_rf_world, 2.00),
            flat_hit(tiny_rf_world, 2.00),
        ];

        let mut tiny_state = ActorGroundingState::default();
        let tiny_sol = tiny_state.solve(
            &tiny_actor,
            &tiny_bones,
            PostureState::Standing,
            Some((1.0, 1.0)),
            Some(&tiny_flat_probes),
            None,
            dt,
        );
        let (tl, _, tlw) = tiny_sol
            .left_foot_target
            .expect("tiny actor left foot target must be emitted");
        let (tr, _, trw) = tiny_sol
            .right_foot_target
            .expect("tiny actor right foot target must be emitted");
        assert!(tlw >= 0.99 && trw >= 0.99);
        assert!(
            Vec3::from_array(tl).distance(tiny_lf_world) < 1e-4,
            "BONES_LIVE_WORLD_SPACE must bypass bone_reanchor on tiny 0.30 m character (left drifted by {:.4} m)",
            Vec3::from_array(tl).distance(tiny_lf_world)
        );
        assert!(
            Vec3::from_array(tr).distance(tiny_rf_world) < 1e-4,
            "BONES_LIVE_WORLD_SPACE must bypass bone_reanchor on tiny 0.30 m character (right drifted by {:.4} m)",
            Vec3::from_array(tr).distance(tiny_rf_world)
        );
        assert_eq!(
            tiny_sol.pelvis_delta_world[2], 0.0,
            "flat ground on tiny 0.30 m character must have exact 0.0 pelvis drop"
        );

        // Verify proportional `pelvis_drop_spring` step-down deadband scales with leg length:
        // for `upper_leg + lower_leg = 0.30 m`, `step_deadband = 0.0024 m` (< legacy 0.01 m),
        // so a 6 mm step-down engages smoothly while flat ground stays 0.0.
        let tiny_step_probes = [
            flat_hit(tiny_lf_world, 1.994),
            flat_hit(tiny_lf_world, 1.994),
            flat_hit(tiny_rf_world, 2.00),
            flat_hit(tiny_rf_world, 2.00),
        ];
        let mut tiny_step_sol = None;
        for _ in 0..30 {
            tiny_step_sol = Some(tiny_state.solve(
                &tiny_actor,
                &tiny_bones,
                PostureState::Standing,
                Some((1.0, 1.0)),
                Some(&tiny_step_probes),
                None,
                dt,
            ));
        }
        assert!(
            tiny_step_sol.unwrap().pelvis_delta_world[2] < -0.002,
            "proportional step_deadband (2.4 mm) must respond to a 6 mm step-down on a 0.30 m skeleton"
        );
    }

    use backlot_bridge::bones::{SKEL_L_CALF, SKEL_R_CALF};

    #[test]
    fn rdr2_six_spine_posture_anti_clip_hysteresis_and_zero_feedback_knee_pole() {
        // 1) RDR2 6-spine Arthur geometry: `SKEL_Spine3` is mid-back only +0.185 m above
        // `SKEL_Pelvis` (< legacy GTA-V 0.20 m magic number), while `SKEL_Head` is +0.59 m above
        // `SKEL_Pelvis`, ground is at `94.483 m`, and calibrated boot heel is `95 mm` (`94.578 m`).
        let ground_z = 94.483f32;
        let heel_m = 0.095f32;
        let skel = SkeletonMetrics::from_measurements_mm(990, 1450, 1780, 445, 425, 95);
        let root_pos = Vec3::new(-137.22, -43.86, ground_z);
        let root_rot = Quat::from_rotation_z(0.65);

        let mut actor = make_actor(
            EntityHandle::new(70914, 1),
            TransformPod::from_glam(root_pos, root_rot),
            skel,
        );
        actor.flags |= ActorStateFlags::IS_PLAYER | ActorStateFlags::BONES_LIVE_WORLD_SPACE;

        let make_bones = |lf_z: f32, rf_z: f32, calf_perturb: Vec3, prone: bool| -> Vec<(u16, TransformPod)> {
            let pel = root_pos + Vec3::new(0.0, 0.0, 1.00);
            let sp3 = if prone {
                pel + Vec3::new(0.0, -0.185, 0.01)
            } else {
                pel + Vec3::new(0.0, 0.0, 0.185)
            };
            let head = if prone {
                pel + Vec3::new(0.0, -0.59, 0.03)
            } else {
                pel + Vec3::new(0.0, 0.0, 0.59)
            };
            let l_thigh = pel + root_rot * Vec3::new(0.095, 0.0, -0.094);
            let r_thigh = pel + root_rot * Vec3::new(-0.095, 0.0, -0.094);
            let l_foot = root_pos + root_rot * Vec3::new(0.18, 0.0, lf_z - ground_z);
            let r_foot = root_pos + root_rot * Vec3::new(-0.18, 0.0, rf_z - ground_z);
            let l_calf = 0.5 * (l_thigh + l_foot) + calf_perturb;
            let r_calf = 0.5 * (r_thigh + r_foot) + calf_perturb;
            vec![
                (SKEL_ROOT, TransformPod::from_glam(pel, root_rot)),
                (SKEL_PELVIS, TransformPod::from_glam(pel, root_rot)),
                (SKEL_SPINE3, TransformPod::from_glam(sp3, root_rot)),
                (SKEL_HEAD, TransformPod::from_glam(head, root_rot)),
                (SKEL_L_THIGH, TransformPod::from_glam(l_thigh, root_rot)),
                (SKEL_L_CALF, TransformPod::from_glam(l_calf, root_rot)),
                (SKEL_L_FOOT, TransformPod::from_glam(l_foot, root_rot)),
                (SKEL_R_THIGH, TransformPod::from_glam(r_thigh, root_rot)),
                (SKEL_R_CALF, TransformPod::from_glam(r_calf, root_rot)),
                (SKEL_R_FOOT, TransformPod::from_glam(r_foot, root_rot)),
            ]
        };

        // Standing 6-spine Arthur MUST pass posture eligibility even though Spine3 is only +0.185 m!
        let standing_bones = make_bones(ground_z + heel_m, ground_z + heel_m, Vec3::ZERO, false);
        let mut st = ActorGroundingState::default();
        let sol = st.solve(
            &actor,
            &standing_bones,
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            1.0 / 60.0,
        );
        assert!(
            sol.alpha_l >= 0.99 && sol.alpha_r >= 0.99,
            "6-spine RDR2 standing Arthur must stay foot-locked (got alpha_l={}, alpha_r={})",
            sol.alpha_l,
            sol.alpha_r
        );
        // Even if ONLY SKEL_Spine3 is present (no Head/Shoulders), vertical cosine = 1.0 >= 0.45!
        let spine3_only: Vec<_> = standing_bones
            .iter()
            .copied()
            .filter(|&(id, _)| id != SKEL_HEAD)
            .collect();
        let mut st_sp3 = ActorGroundingState::default();
        let sol_sp3 = st_sp3.solve(
            &actor,
            &spine3_only,
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            1.0 / 60.0,
        );
        assert!(sol_sp3.alpha_l >= 0.99 && sol_sp3.alpha_r >= 0.99);

        // Prone horizontal spine MUST still be rejected!
        let prone_bones = make_bones(ground_z + heel_m, ground_z + heel_m, Vec3::ZERO, true);
        let mut st_prone = ActorGroundingState::default();
        let sol_prone = st_prone.solve(
            &actor,
            &prone_bones,
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            1.0 / 60.0,
        );
        assert_eq!(sol_prone.alpha_l, 0.0);
        assert_eq!(sol_prone.alpha_r, 0.0);

        // 2) Post-IK readback loop when unlocked (`alpha = 0.0`) with raw foot 2.8 cm below ceiling:
        // Previously toggled `weight = 1.0 -> 0.0 -> 1.0 -> 0.0` every single frame (Nyquist blur!).
        // With `AntiClipHoldState`, weight MUST remain steady with ZERO binary flips!
        let mut st_ac = ActorGroundingState::default();
        let raw_low_z = ground_z + heel_m - 0.028;
        let mut observed_z = raw_low_z;
        let mut weights = Vec::new();
        for _ in 0..8 {
            let b = make_bones(observed_z, ground_z + heel_m, Vec3::ZERO, false);
            let s = st_ac.solve(
                &actor,
                &b,
                PostureState::Standing,
                Some((0.0, 0.0)),
                None,
                None,
                1.0 / 60.0,
            );
            let (next_z, w) = match s.left_foot_target {
                Some((t, _, w)) => (raw_low_z + (t[2] - raw_low_z) * w, w),
                None => (raw_low_z, 0.0),
            };
            observed_z = next_z;
            weights.push(w);
        }
        for pair in weights.windows(2) {
            assert!(
                (pair[1] - pair[0]).abs() < 0.25,
                "anti-clip weight must NEVER bang-bang oscillate on post-IK readback! weights={weights:?}"
            );
        }
        assert!(
            weights.iter().all(|&w| w > 0.5),
            "anti-clip hold must maintain smooth protection without dropping to 0 on readback: {weights:?}"
        );

        // 3) Zero-feedback anatomical knee pole: perturbing `SKEL_L_Calf` MUST NOT move the pole!
        for yaw_deg in [0.0f32, 37.0, 90.0, 180.0, -90.0] {
            let rot = Quat::from_rotation_z(yaw_deg.to_radians());
            let mut a_yaw = actor.clone();
            a_yaw.root = TransformPod::from_glam(root_pos, rot);
            let fwd = rot * Vec3::NEG_Y;

            let b0 = make_bones(ground_z + heel_m, ground_z + heel_m, Vec3::ZERO, false);
            let b1 = make_bones(
                ground_z + heel_m,
                ground_z + heel_m,
                Vec3::new(0.25, -0.30, 0.10),
                false,
            );
            let mut s0 = ActorGroundingState::default();
            let mut s1 = ActorGroundingState::default();
            let (_, p0, _) = s0
                .solve(&a_yaw, &b0, PostureState::Standing, Some((1.0, 1.0)), None, None, 1.0 / 60.0)
                .left_foot_target
                .unwrap();
            let (_, p1, _) = s1
                .solve(&a_yaw, &b1, PostureState::Standing, Some((1.0, 1.0)), None, None, 1.0 / 60.0)
                .left_foot_target
                .unwrap();
            assert!(
                Vec3::from_array(p0).distance(Vec3::from_array(p1)) < 1e-6,
                "yaw={yaw_deg}: knee pole must be 100% invariant to previous tick's calf position!"
            );
            // Pole must lie strictly anterior to the hip-foot midpoint along `root_rot * -Y`.
            let l_hip = b0.iter().find_map(|&(id, tf)| (id == SKEL_L_THIGH).then_some(tf.position_vec3())).unwrap();
            let l_ft = b0.iter().find_map(|&(id, tf)| (id == SKEL_L_FOOT).then_some(tf.position_vec3())).unwrap();
            let rel = Vec3::from_array(p0) - 0.5 * (l_hip + l_ft);
            assert!(
                rel.dot(fwd) > 0.30,
                "yaw={yaw_deg}: knee pole must project strictly forward along actor facing (dot={})",
                rel.dot(fwd)
            );
        }
    }

    #[test]
    fn kneeling_geometry_yields_standing_foot_lock_while_preserving_horizontal_ankle_clearance() {
        let mut skel = SkeletonMetrics::preset_average();
        skel.heel_offset_mm = 100; // Standing boot heel height (~10 cm).
        let ground_z = 50.0f32;
        let root_pos = Vec3::new(0.0, 0.0, ground_z);
        let mut actor = make_actor(
            EntityHandle::new(77, 1),
            TransformPod::from_glam(root_pos, Quat::IDENTITY),
            skel,
        );
        actor.flags.insert(ActorStateFlags::BONES_LIVE_WORLD_SPACE);

        // Both knees resting on the ground (`z = ground + 0.055 m`), pelvis lowered to `0.50 m`,
        // ankles lying horizontally behind knees at `z = ground + 0.065 m`.
        let kneel_bones = vec![
            (SKEL_PELVIS, TransformPod::from_glam(Vec3::new(0.0, 0.0, ground_z + 0.50), Quat::IDENTITY)),
            (SKEL_HEAD, TransformPod::from_glam(Vec3::new(0.0, 0.0, ground_z + 1.15), Quat::IDENTITY)),
            (SKEL_L_THIGH, TransformPod::from_glam(Vec3::new(0.10, 0.0, ground_z + 0.48), Quat::IDENTITY)),
            (SKEL_R_THIGH, TransformPod::from_glam(Vec3::new(-0.10, 0.0, ground_z + 0.48), Quat::IDENTITY)),
            (SKEL_L_CALF, TransformPod::from_glam(Vec3::new(0.11, -0.02, ground_z + 0.055), Quat::IDENTITY)),
            (SKEL_R_CALF, TransformPod::from_glam(Vec3::new(-0.11, -0.02, ground_z + 0.055), Quat::IDENTITY)),
            (SKEL_L_FOOT, TransformPod::from_glam(Vec3::new(0.11, 0.36, ground_z + 0.065), Quat::IDENTITY)),
            (SKEL_R_FOOT, TransformPod::from_glam(Vec3::new(-0.11, 0.36, ground_z + 0.065), Quat::IDENTITY)),
        ];

        assert!(is_actor_kneeling_geometry(0.50, 0.055, 0.43, 0.42));
        assert!(!is_actor_kneeling_geometry(0.98, 0.47, 0.43, 0.42)); // Standing
        assert!(!is_actor_kneeling_geometry(0.58, 0.35, 0.43, 0.42)); // Squatting (knees high)

        // Even if node-level posture is `Standing` (because the partner actor is standing!),
        // the kneeling actor MUST yield standing flat-boot foot-lock AND not be yanked upward by
        // the 10 cm standing boot heel offset.
        let mut st = ActorGroundingState::default();
        let sol = st.solve(
            &actor,
            &kneel_bones,
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            1.0 / 60.0,
        );
        assert_eq!(sol.alpha_l, 0.0);
        assert_eq!(sol.alpha_r, 0.0);
        assert!(
            sol.left_foot_target.is_none() && sol.right_foot_target.is_none(),
            "kneeling ankles at +6.5 cm must not trigger standing 10 cm boot-heel anti-clip pushback"
        );
    }

    fn make_contact(pt: Vec3, ground_z: f32, normal: Vec3) -> backlot_bridge::TerrainContactSample {
        backlot_bridge::TerrainContactSample {
            point_world: pt.to_array(),
            ground_z,
            normal: normal.normalize().to_array(),
            clearance_m: pt.z - ground_z,
            hit_entity: None,
            material_hash: 0,
            valid: true,
        }
    }

    #[test]
    fn kneeling_terrain_adaptation_handles_6cm_knee_split_within_10mm() {
        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(
            EntityHandle::new(80, 1),
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            skel,
        );
        // Kneeling pose authored on flat z = 0 (`calf` at +5.5 cm, `foot` behind at +6.5 cm).
        let bones = vec![
            (SKEL_PELVIS, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.50), Quat::IDENTITY)),
            (SKEL_L_CALF, TransformPod::from_glam(Vec3::new(0.11, -0.02, 0.055), Quat::IDENTITY)),
            (SKEL_R_CALF, TransformPod::from_glam(Vec3::new(-0.11, -0.02, 0.055), Quat::IDENTITY)),
            (SKEL_L_FOOT, TransformPod::from_glam(Vec3::new(0.11, 0.36, 0.065), Quat::IDENTITY)),
            (SKEL_R_FOOT, TransformPod::from_glam(Vec3::new(-0.11, 0.36, 0.065), Quat::IDENTITY)),
        ];

        // Uneven terrain: left knee sits on a +6 cm mound (`z = 0.06`), right knee at `z = 0.00`.
        let terrain = ActorTerrainPerception {
            actor: actor.handle,
            pelvis: make_contact(Vec3::new(0.0, 0.0, 0.50), 0.03, Vec3::Z),
            left_foot: make_contact(Vec3::new(0.11, 0.36, 0.065), 0.05, Vec3::Z),
            right_foot: make_contact(Vec3::new(-0.11, 0.36, 0.065), 0.00, Vec3::Z),
            left_knee: make_contact(Vec3::new(0.11, -0.02, 0.055), 0.06, Vec3::Z),
            right_knee: make_contact(Vec3::new(-0.11, -0.02, 0.055), 0.00, Vec3::Z),
            slope_deg: 0.0,
            avg_normal: [0.0, 0.0, 1.0],
        };

        let out = solve_kneeling_terrain_adaptation(&actor, &bones, &terrain);
        assert!(out.valid);
        assert!(
            out.max_knee_error_mm <= 10.0,
            "both knees must sit within ±10 mm (got {} mm)",
            out.max_knee_error_mm
        );
        // Smooth pelvis compromise sits midway (+3 cm) between the +6 cm and 0 cm knee targets.
        assert!((out.pelvis_offset_z_m - 0.03).abs() < 1e-3, "pelvis_offset_z={}", out.pelvis_offset_z_m);
        assert!((out.left_knee_z_offset_m - 0.03).abs() < 1e-3);
        assert!((out.right_knee_z_offset_m + 0.03).abs() < 1e-3);

        let lk = out.left_knee_target.expect("left knee target");
        let rk = out.right_knee_target.expect("right knee target");
        let l_err_mm = (lk[2] - (0.06 + KNEELING_KNEE_CONTACT_RADIUS_M)).abs() * 1000.0;
        let r_err_mm = (rk[2] - (0.00 + KNEELING_KNEE_CONTACT_RADIUS_M)).abs() * 1000.0;
        assert!(l_err_mm < 1.0 && r_err_mm < 1.0, "l={l_err_mm} mm, r={r_err_mm} mm");
        // Cross-knee 6 cm split induces measurable roll alignment.
        assert!(out.pelvis_roll_rad.abs() > 0.15, "roll={}", out.pelvis_roll_rad);
        // Both shins rest on or above their local ground surfaces without clipping.
        let ls = out.left_shin_target.expect("left shin");
        let rs = out.right_shin_target.expect("right shin");
        assert!(ls[2] >= 0.05 + KNEELING_ANKLE_CONTACT_RADIUS_M - 0.005);
        assert!(rs[2] >= 0.00 + KNEELING_ANKLE_CONTACT_RADIUS_M - 0.005);
    }

    #[test]
    fn kneeling_terrain_adaptation_aligns_pelvis_and_shins_on_12_degree_slope() {
        let skel = SkeletonMetrics::preset_average();
        let actor = make_actor(
            EntityHandle::new(81, 1),
            TransformPod::from_glam(Vec3::ZERO, Quat::IDENTITY),
            skel,
        );
        let bones = vec![
            (SKEL_PELVIS, TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.50), Quat::IDENTITY)),
            (SKEL_L_CALF, TransformPod::from_glam(Vec3::new(0.11, -0.02, 0.055), Quat::IDENTITY)),
            (SKEL_R_CALF, TransformPod::from_glam(Vec3::new(-0.11, -0.02, 0.055), Quat::IDENTITY)),
            (SKEL_L_FOOT, TransformPod::from_glam(Vec3::new(0.11, 0.36, 0.065), Quat::IDENTITY)),
            (SKEL_R_FOOT, TransformPod::from_glam(Vec3::new(-0.11, 0.36, 0.065), Quat::IDENTITY)),
        ];

        // 12° hillside rising along -Y (forward) so knees are higher than ankles behind them.
        let slope_rad = 12.0f32.to_radians();
        let tan = slope_rad.tan();
        let n = Vec3::new(0.0, slope_rad.sin(), slope_rad.cos()).normalize();
        let z_at = |y: f32| -tan * y;

        let terrain = ActorTerrainPerception {
            actor: actor.handle,
            pelvis: make_contact(Vec3::new(0.0, 0.0, 0.50), z_at(0.0), n),
            left_foot: make_contact(Vec3::new(0.11, 0.36, 0.065), z_at(0.36), n),
            right_foot: make_contact(Vec3::new(-0.11, 0.36, 0.065), z_at(0.36), n),
            left_knee: make_contact(Vec3::new(0.11, -0.02, 0.055), z_at(-0.02), n),
            right_knee: make_contact(Vec3::new(-0.11, -0.02, 0.055), z_at(-0.02), n),
            slope_deg: 12.0,
            avg_normal: n.to_array(),
        };

        let out = solve_kneeling_terrain_adaptation(&actor, &bones, &terrain);
        assert!(out.valid);
        assert!(out.max_knee_error_mm <= 10.0);
        assert!((out.slope_deg - 12.0).abs() < 0.2, "slope_deg={}", out.slope_deg);
        assert!(
            (out.pelvis_pitch_rad.abs() - slope_rad).abs() < 0.02,
            "pelvis pitch should track 12° slope: {} vs {}",
            out.pelvis_pitch_rad.to_degrees(),
            12.0
        );
        // Shins trail downhill behind knees (`y = +0.36 -> z_at = -0.076 m`) without floating.
        let ls = out.left_shin_target.expect("left shin");
        assert!(
            (ls[2] - (z_at(0.36) + KNEELING_ANKLE_CONTACT_RADIUS_M)).abs() < 0.015,
            "shin z={} vs expected={}",
            ls[2],
            z_at(0.36) + KNEELING_ANKLE_CONTACT_RADIUS_M
        );
    }

    #[test]
    fn obstacle_free_paired_staging_contour_aligns_on_12_degree_slope() {
        let slope_rad = 12.0f32.to_radians();
        let n = Vec3::new(-slope_rad.sin(), 0.0, slope_rad.cos()).normalize();
        let perception = WorldPerceptionSnapshot {
            tick: 1,
            actor_terrain: vec![ActorTerrainPerception {
                actor: EntityHandle::new(1, 1),
                slope_deg: 12.0,
                avg_normal: n.to_array(),
                ..ActorTerrainPerception::default()
            }],
            ..WorldPerceptionSnapshot::default()
        };

        // Preferred yaw = +90° (pointing directly uphill along +X). Solver should contour-align to
        // 0° or 180° (along ±Y) so both partners stand on identical elevation.
        let staged = solve_obstacle_free_paired_staging(
            Vec3::new(0.0, 0.0, 2.0),
            std::f32::consts::FRAC_PI_2,
            0.80,
            0.30,
            &perception,
        );
        assert!(staged.obstruction_free);
        assert_eq!(staged.max_penetration_m, 0.0);
        assert!(staged.contour_aligned);
        assert!((staged.slope_deg - 12.0).abs() < 0.1);
        assert!(
            (staged.pos_a[2] - staged.pos_b[2]).abs() < 1e-3,
            "contour-aligned pair must share level elevation: A={} B={}",
            staged.pos_a[2],
            staged.pos_b[2]
        );
        assert_eq!(staged.lateral_offset_m, [0.0, 0.0]);
    }

    #[test]
    fn obstacle_free_paired_staging_avoids_wall_and_table_with_zero_aabb_interpenetration() {
        use backlot_bridge::ObstacleKind;

        let wall = WorldObstacle {
            entity: None,
            kind: ObstacleKind::Wall,
            center_world: [0.0, -0.55, 1.2],
            half_extents: [3.0, 0.10, 1.2],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.45,
            normal_toward_actor: [0.0, 1.0, 0.0],
        };
        let table = WorldObstacle {
            entity: Some(EntityHandle::new(900, 1)),
            kind: ObstacleKind::Furniture,
            center_world: [0.55, 0.65, 0.40],
            half_extents: [0.35, 0.30, 0.40],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.40,
            normal_toward_actor: [0.0, -1.0, 0.0],
        };
        let perception = WorldPerceptionSnapshot {
            tick: 1,
            obstacles: vec![wall, table],
            ..WorldPerceptionSnapshot::default()
        };

        // Preferred yaw 0° puts Actor B at (0, -0.40) into the wall and Actor A at (0, +0.40)
        // too close to the table; rotating parallel (±90°) clears both at zero lateral offset.
        let radius = 0.30;
        let staged = solve_obstacle_free_paired_staging(
            Vec3::ZERO,
            0.0,
            0.80,
            radius,
            &perception,
        );
        assert!(staged.obstruction_free, "expected clear staging: {:?}", staged);
        assert_eq!(staged.max_penetration_m, 0.0);
        assert!(staged.min_clearance_m >= -1e-5);
        assert!(
            staged.yaw_deviation_rad > 10.0f32.to_radians(),
            "must rotate away from blocking wall (yaw_dev={} deg)",
            staged.yaw_deviation_rad.to_degrees()
        );
        let off_len = staged.lateral_offset_m[0].hypot(staged.lateral_offset_m[1]);
        assert!(off_len <= STAGED_PAIR_MAX_LATERAL_OFFSET_M + 1e-5);

        // Explicit zero-interpenetration AABB verification for both actors & corridor midpoint.
        let pa = Vec3::from_array(staged.pos_a);
        let pb = Vec3::from_array(staged.pos_b);
        for obs in &perception.obstacles {
            for (pt, r) in [(pa, radius), (pb, radius), (0.5 * (pa + pb), radius * 0.35)] {
                let sdist = obstacle_horizontal_signed_dist(obs, pt, 0.05, 1.80).unwrap();
                assert!(
                    sdist >= r - 1e-4,
                    "interpenetration detected against {:?}: dist={sdist} < r={r}",
                    obs.kind
                );
            }
        }
    }

    #[test]
    fn obstacle_free_paired_staging_uses_lateral_offset_when_wall_is_closer_than_radius() {
        use backlot_bridge::ObstacleKind;

        // Wall face at y = -0.20 (closer than actor_radius = 0.30 at anchor y = 0.0), so rotation
        // alone cannot clear the wall — solver must combine lateral offset <= 0.35 m + parallel yaw.
        let wall = WorldObstacle {
            entity: None,
            kind: ObstacleKind::Wall,
            center_world: [0.0, -0.30, 1.2],
            half_extents: [4.0, 0.10, 1.2],
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.20,
            normal_toward_actor: [0.0, 1.0, 0.0],
        };
        let perception = WorldPerceptionSnapshot {
            tick: 2,
            obstacles: vec![wall],
            ..WorldPerceptionSnapshot::default()
        };

        let radius = 0.30;
        let staged = solve_obstacle_free_paired_staging(Vec3::ZERO, 0.0, 0.80, radius, &perception);
        assert!(staged.obstruction_free, "{:?}", staged);
        assert_eq!(staged.max_penetration_m, 0.0);
        let off = staged.lateral_offset_m[0].hypot(staged.lateral_offset_m[1]);
        assert!(off > 0.05 && off <= STAGED_PAIR_MAX_LATERAL_OFFSET_M + 1e-5, "off={off}");
        assert!(staged.pos_a[1] >= -0.20 + radius - 1e-4);
        assert!(staged.pos_b[1] >= -0.20 + radius - 1e-4);
    }

    #[test]
    fn obstacle_avoidance_pole_bias_bows_elbows_clear_of_tables_and_walls() {
        use backlot_bridge::ObstacleKind;

        let shoulder = Vec3::new(-0.20, 0.0, 1.35);
        let hand = Vec3::new(-0.20, -0.50, 0.90);
        let default_pole = Vec3::new(-0.35, 0.05, 0.90);

        // No obstacles -> exact identity.
        assert_eq!(
            compute_obstacle_avoidance_pole_bias(shoulder, hand, default_pole, &[]),
            default_pole
        );

        // 1. Table beneath the reaching arm: elbow pole must lift upward (+Z) clear of tabletop.
        let table = WorldObstacle {
            entity: Some(EntityHandle::new(10, 1)),
            kind: ObstacleKind::Furniture,
            center_world: [-0.25, -0.25, 0.40],
            half_extents: [0.50, 0.45, 0.40], // tabletop at z = 0.80
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.20,
            normal_toward_actor: [0.0, 1.0, 0.0],
        };
        let lifted_pole =
            compute_obstacle_avoidance_pole_bias(shoulder, hand, default_pole, &[table]);
        assert!(
            lifted_pole.z > default_pole.z + 0.05,
            "tabletop must bias elbow pole upward: default={} biased={}",
            default_pole.z,
            lifted_pole.z
        );
        let ik_table = solve_two_bone_ik(shoulder, hand, lifted_pole, 0.34, 0.32);
        assert!(!ik_table.pole_flip_detected);
        assert!(ik_table.mid_joint[2] > 0.85, "elbow should clear tabletop z=0.80: {:?}", ik_table.mid_joint);

        // 2. Wall to the right (-X) of the arm: elbow pole must bow inward (+X) away from wall.
        let hand_fwd = Vec3::new(-0.20, -0.50, 1.30);
        let pole_out = Vec3::new(-0.50, -0.25, 1.25);
        let wall = WorldObstacle {
            entity: None,
            kind: ObstacleKind::Wall,
            center_world: [-0.70, -0.25, 1.0],
            half_extents: [0.20, 0.80, 1.0], // wall face at x = -0.50
            rotation: [0.0, 0.0, 0.0, 1.0],
            nearest_dist_m: 0.30,
            normal_toward_actor: [1.0, 0.0, 0.0],
        };
        let wall_pole =
            compute_obstacle_avoidance_pole_bias(shoulder, hand_fwd, pole_out, &[wall]);
        assert!(
            wall_pole.x > pole_out.x + 0.05,
            "wall at -X must bias elbow pole toward +X: default={} biased={}",
            pole_out.x,
            wall_pole.x
        );
        let ik_wall = solve_two_bone_ik(shoulder, hand_fwd, wall_pole, 0.34, 0.32);
        assert!(!ik_wall.pole_flip_detected);
        assert!(
            ik_wall.mid_joint[0] > -0.45,
            "elbow must bow clear of wall face x=-0.50: {:?}",
            ik_wall.mid_joint
        );
    }

    #[test]
    fn kneeling_hysteresis_and_blend_prevent_leg_spasm_near_threshold() {
        let skel = SkeletonMetrics::preset_average();
        let leg_len = ((skel.upper_leg_mm + skel.lower_leg_mm) as f32 / 1000.0).max(0.20);
        let low_leg = (skel.lower_leg_mm as f32 / 1000.0).max(0.10);
        let heel_m = skel.heel_offset_mm as f32 / 1000.0;

        let mut actor = make_actor(EntityHandle::new(1, 1), TransformPod::IDENTITY, skel);
        actor.flags.insert(backlot_bridge::ActorStateFlags::BONES_LIVE_WORLD_SPACE);
        let make_bones = |pz: f32, kz: f32| -> Vec<(u16, TransformPod)> {
            vec![
                (SKEL_PELVIS, TransformPod::from_glam(Vec3::new(0.0, 0.0, pz), Quat::IDENTITY)),
                (SKEL_SPINE3, TransformPod::from_glam(Vec3::new(0.0, 0.0, pz + 0.45), Quat::IDENTITY)),
                (SKEL_L_THIGH, TransformPod::from_glam(Vec3::new(-0.10, 0.0, pz), Quat::IDENTITY)),
                (SKEL_R_THIGH, TransformPod::from_glam(Vec3::new(0.10, 0.0, pz), Quat::IDENTITY)),
                (SKEL_L_CALF, TransformPod::from_glam(Vec3::new(-0.10, 0.0, kz), Quat::IDENTITY)),
                (SKEL_R_CALF, TransformPod::from_glam(Vec3::new(0.10, 0.0, kz), Quat::IDENTITY)),
                (SKEL_L_FOOT, TransformPod::from_glam(Vec3::new(-0.10, 0.0, heel_m), Quat::IDENTITY)),
                (SKEL_R_FOOT, TransformPod::from_glam(Vec3::new(0.10, 0.0, heel_m), Quat::IDENTITY)),
            ]
        };

        let mut state = ActorGroundingState::default();
        let dt = 1.0 / 60.0;
        // 1. Start in standing posture -> foot-lock fully active.
        let s0 = state.solve(
            &actor,
            &make_bones(0.95 * leg_len, 1.05 * low_leg),
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            dt,
        );
        assert!(s0.alpha_l > 0.99 && !state.kneeling_latched);

        // 2. Drop smoothly below latch threshold (0.68 * leg_len, 0.25 * low_leg):
        // blend must ramp smoothly rather than snapping in 1 tick, then oscillate inside
        // the hysteresis band [0.73..0.77 * leg_len] / [0.32..0.38 * low_leg] without flipping!
        let mut weights = Vec::new();
        for tick in 0..45 {
            let (pz, kz) = if tick % 2 == 0 {
                (0.68 * leg_len, 0.25 * low_leg)
            } else {
                // Inside hysteresis deadband: above entry threshold (0.72 / 0.30), below exit (0.80 / 0.42).
                (0.76 * leg_len, 0.36 * low_leg)
            };
            let sol = state.solve(
                &actor,
                &make_bones(pz, kz),
                PostureState::Standing,
                Some((1.0, 1.0)),
                None,
                None,
                dt,
            );
            assert!(
                state.kneeling_latched,
                "kneeling latch must stay engaged in hysteresis deadband on tick {tick}"
            );
            weights.push(sol.alpha_l);
        }

        let max_jump = weights.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0_f32, f32::max);
        assert!(
            max_jump < 0.20,
            "foot lock must blend smoothly instead of 1-frame snap (max jump {max_jump:.3}): {weights:?}"
        );
        assert!(
            *weights.last().unwrap() < 0.05,
            "foot lock must decay smoothly toward 0 while latched kneeling: {weights:?}"
        );
        // Zero sign-reversal spasms once decayed:
        assert!(
            weights.windows(2).all(|w| w[1] <= w[0] + 1e-5),
            "alpha_l must decay monotonically without oscillating in hysteresis band: {weights:?}"
        );

        // 3. Rise above exit thresholds (0.84 * leg_len, 0.50 * low_leg) -> unlatches smoothly.
        let s_exit = state.solve(
            &actor,
            &make_bones(0.84 * leg_len, 0.50 * low_leg),
            PostureState::Standing,
            Some((1.0, 1.0)),
            None,
            None,
            dt,
        );
        assert!(!state.kneeling_latched);
        assert!(s_exit.alpha_l < 0.25, "recovery must blend smoothly rather than popping");
    }
}
