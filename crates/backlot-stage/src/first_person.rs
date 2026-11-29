//! First-person camera horizon stabilization and clamped free-look blending.
//!
//! Uses `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left, `-X` right).

use std::f32::consts::{FRAC_PI_2, PI};

use backlot_bridge::TransformPod;
use glam::{Quat, Vec3};

const FREE_LOOK_SMOOTH_HZ: f32 = 12.0;

/// Configuration for [`FirstPersonStabilizer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstPersonStabilizerConfig {
    pub horizon_cutoff_hz: f32,
    pub max_free_look_yaw_deg: f32,
    pub max_free_look_pitch_deg: f32,
    pub hide_local_head: bool,
    pub near_clip_m: f32,
}

impl Default for FirstPersonStabilizerConfig {
    fn default() -> Self {
        Self {
            horizon_cutoff_hz: 1.2,
            max_free_look_yaw_deg: 60.0,
            max_free_look_pitch_deg: 40.0,
            hide_local_head: true,
            near_clip_m: 0.05,
        }
    }
}

/// Stabilized first-person camera output for rendering and local-head culling.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstPersonCameraOutput {
    pub world_pos: [f32; 3],
    pub world_rot: [f32; 4],
    pub hide_local_head: bool,
    pub near_clip_m: f32,
}

/// Framerate-independent horizon-stabilized first-person camera filter with clamped free-look.
#[derive(Debug, Clone)]
pub struct FirstPersonStabilizer {
    config: FirstPersonStabilizerConfig,
    initialized: bool,
    filtered_horizon: Quat,
    last_yaw_rot: Quat,
    last_pos: Vec3,
    free_look_yaw_deg: f32,
    free_look_pitch_deg: f32,
}

impl FirstPersonStabilizer {
    /// Create a new stabilizer with `config`.
    pub fn new(config: FirstPersonStabilizerConfig) -> Self {
        Self {
            config,
            initialized: false,
            filtered_horizon: Quat::IDENTITY,
            last_yaw_rot: Quat::IDENTITY,
            last_pos: Vec3::ZERO,
            free_look_yaw_deg: 0.0,
            free_look_pitch_deg: 0.0,
        }
    }

    /// Return the active stabilizer configuration.
    pub fn config(&self) -> FirstPersonStabilizerConfig {
        self.config
    }

    /// Update the stabilizer configuration.
    pub fn set_config(&mut self, config: FirstPersonStabilizerConfig) {
        self.config = config;
    }

    /// Reset internal filter state to uninitialized.
    pub fn reset(&mut self) {
        self.initialized = false;
        self.filtered_horizon = Quat::IDENTITY;
        self.last_yaw_rot = Quat::IDENTITY;
        self.last_pos = Vec3::ZERO;
        self.free_look_yaw_deg = 0.0;
        self.free_look_pitch_deg = 0.0;
    }

    /// Return the current smoothed and clamped `(yaw_deg, pitch_deg)` free-look angles.
    pub fn current_free_look_deg(&self) -> (f32, f32) {
        (self.free_look_yaw_deg, self.free_look_pitch_deg)
    }

    /// Advance the horizon stabilizer and free-look blender by `dt` seconds.
    pub fn step(
        &mut self,
        head_world: TransformPod,
        free_look_yaw_deg: f32,
        free_look_pitch_deg: f32,
        dt: f32,
    ) -> FirstPersonCameraOutput {
        let raw_pos = head_world.position_vec3();
        let head_pos = if raw_pos.is_finite() {
            raw_pos
        } else {
            self.last_pos
        };
        let head_rot = sanitize_quat(head_world.rotation_quat());

        let max_yaw = sanitize_limit(self.config.max_free_look_yaw_deg, 60.0);
        let max_pitch = sanitize_limit(self.config.max_free_look_pitch_deg, 40.0);
        let target_yaw = sanitize_f32(free_look_yaw_deg).clamp(-max_yaw, max_yaw);
        let target_pitch = sanitize_f32(free_look_pitch_deg).clamp(-max_pitch, max_pitch);

        let (q_yaw, q_horizon) = decompose_yaw_and_horizon(head_rot);

        if !self.initialized {
            self.initialized = true;
            self.last_pos = head_pos;
            self.last_yaw_rot = q_yaw;
            self.filtered_horizon = q_horizon;
            if dt.is_finite() && dt > 0.0 {
                let fl_alpha = low_pass_alpha(FREE_LOOK_SMOOTH_HZ, dt);
                self.free_look_yaw_deg =
                    (self.free_look_yaw_deg + (target_yaw - self.free_look_yaw_deg) * fl_alpha)
                        .clamp(-max_yaw, max_yaw);
                self.free_look_pitch_deg = (self.free_look_pitch_deg
                    + (target_pitch - self.free_look_pitch_deg) * fl_alpha)
                    .clamp(-max_pitch, max_pitch);
            }
        } else if dt.is_finite() && dt > 0.0 {
            self.last_pos = head_pos;
            self.last_yaw_rot = q_yaw;

            let cutoff_hz = sanitize_positive(self.config.horizon_cutoff_hz, 1.2);
            let alpha = low_pass_alpha(cutoff_hz, dt);
            let mut target_horizon = q_horizon;
            if self.filtered_horizon.dot(target_horizon) < 0.0 {
                target_horizon = -target_horizon;
            }
            self.filtered_horizon =
                sanitize_quat(self.filtered_horizon.slerp(target_horizon, alpha));

            let fl_alpha = low_pass_alpha(FREE_LOOK_SMOOTH_HZ, dt);
            self.free_look_yaw_deg =
                (self.free_look_yaw_deg + (target_yaw - self.free_look_yaw_deg) * fl_alpha)
                    .clamp(-max_yaw, max_yaw);
            self.free_look_pitch_deg =
                (self.free_look_pitch_deg + (target_pitch - self.free_look_pitch_deg) * fl_alpha)
                    .clamp(-max_pitch, max_pitch);
        }

        let stabilized_head = sanitize_quat(self.last_yaw_rot * self.filtered_horizon);
        let free_look_rot = Quat::from_rotation_z(self.free_look_yaw_deg.to_radians())
            * Quat::from_rotation_x(self.free_look_pitch_deg.to_radians());
        let world_rot = sanitize_quat(stabilized_head * free_look_rot);

        let near_clip_m = sanitize_positive(self.config.near_clip_m, 0.05);

        FirstPersonCameraOutput {
            world_pos: self.last_pos.to_array(),
            world_rot: world_rot.to_array(),
            hide_local_head: self.config.hide_local_head,
            near_clip_m,
        }
    }
}

impl Default for FirstPersonStabilizer {
    fn default() -> Self {
        Self::new(FirstPersonStabilizerConfig::default())
    }
}

fn decompose_yaw_and_horizon(rot: Quat) -> (Quat, Quat) {
    let fwd = rot * Vec3::NEG_Y;
    let flat = Vec3::new(fwd.x, fwd.y, 0.0);
    let q_yaw = if flat.length_squared() > 1e-8 {
        let yaw = flat.y.atan2(flat.x) + FRAC_PI_2;
        Quat::from_rotation_z(yaw).normalize()
    } else {
        Quat::IDENTITY
    };
    let q_horizon = sanitize_quat(q_yaw.inverse() * rot);
    (q_yaw, q_horizon)
}

fn low_pass_alpha(cutoff_hz: f32, dt: f32) -> f32 {
    if !cutoff_hz.is_finite() || cutoff_hz <= 0.0 || !dt.is_finite() || dt <= 0.0 {
        return 0.0;
    }
    let omega = 2.0 * PI * cutoff_hz;
    let alpha = 1.0 - (-omega * dt).exp();
    if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

fn sanitize_limit(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.abs()
    } else {
        fallback
    }
}

fn sanitize_positive(v: f32, fallback: f32) -> f32 {
    if v.is_finite() && v > 1e-6 {
        v
    } else {
        fallback
    }
}

fn sanitize_quat(q: Quat) -> Quat {
    if q.is_finite() && q.length_squared() > 1e-12 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pitch_oscillation_4hz_attenuated_at_least_65_percent() {
        let mut stabilizer = FirstPersonStabilizer::default();
        let dt = 1.0 / 60.0;
        let total_steps = 180; // 3.0 seconds
        let mut max_out_pitch_deg = 0.0_f32;

        for step in 0..total_steps {
            let t = step as f32 * dt;
            let in_pitch_deg = 15.0 * (2.0 * PI * 4.0 * t).sin();
            let head = TransformPod::from_glam(
                Vec3::new(0.0, 0.0, 1.65),
                Quat::from_rotation_x(in_pitch_deg.to_radians()),
            );
            let out = stabilizer.step(head, 0.0, 0.0, dt);

            if step >= 60 {
                // Measure steady-state peak pitch after 1s transient.
                let q = Quat::from_array(out.world_rot);
                let fwd = q * Vec3::NEG_Y;
                let pitch_deg = (-fwd.z).asin().to_degrees().abs();
                max_out_pitch_deg = max_out_pitch_deg.max(pitch_deg);
            }
        }

        let attenuation = 1.0 - (max_out_pitch_deg / 15.0);
        assert!(
            attenuation >= 0.65,
            "expected >= 65% attenuation of 4Hz +-15deg pitch jolt, got {:.1}% (peak {:.2} deg)",
            attenuation * 100.0,
            max_out_pitch_deg
        );
    }

    #[test]
    fn free_look_clamped_strictly_to_60_and_40_degrees() {
        let mut stabilizer = FirstPersonStabilizer::default();
        let head = TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.6), Quat::IDENTITY);

        // Positive extreme
        for _ in 0..200 {
            let out = stabilizer.step(head, 150.0, 120.0, 1.0 / 60.0);
            let (yaw, pitch) = stabilizer.current_free_look_deg();
            assert!(yaw <= 60.0 + 1e-4, "yaw exceeded +60 deg: {yaw}");
            assert!(pitch <= 40.0 + 1e-4, "pitch exceeded +40 deg: {pitch}");
            assert!(Quat::from_array(out.world_rot).is_finite());
        }
        let (yaw_pos, pitch_pos) = stabilizer.current_free_look_deg();
        assert!((yaw_pos - 60.0).abs() < 0.05, "yaw_pos={yaw_pos}");
        assert!((pitch_pos - 40.0).abs() < 0.05, "pitch_pos={pitch_pos}");

        // Negative extreme
        for _ in 0..300 {
            let out = stabilizer.step(head, -200.0, -180.0, 1.0 / 60.0);
            let (yaw, pitch) = stabilizer.current_free_look_deg();
            assert!(yaw >= -60.0 - 1e-4, "yaw exceeded -60 deg: {yaw}");
            assert!(pitch >= -40.0 - 1e-4, "pitch exceeded -40 deg: {pitch}");
            assert!(Quat::from_array(out.world_rot).is_finite());
        }
        let (yaw_neg, pitch_neg) = stabilizer.current_free_look_deg();
        assert!((yaw_neg + 60.0).abs() < 0.05, "yaw_neg={yaw_neg}");
        assert!((pitch_neg + 40.0).abs() < 0.05, "pitch_neg={pitch_neg}");
    }

    #[test]
    fn nan_and_zero_dt_are_safe() {
        let mut stabilizer = FirstPersonStabilizer::default();
        let valid_head = TransformPod::from_glam(Vec3::new(1.0, 2.0, 1.7), Quat::IDENTITY);
        let init_out = stabilizer.step(valid_head, 10.0, -5.0, 1.0 / 60.0);

        let nan_head = TransformPod {
            position: [f32::NAN, f32::INFINITY, -f32::INFINITY],
            rotation: [f32::NAN, 0.0, 0.0, 0.0],
        };
        let out_nan = stabilizer.step(nan_head, f32::NAN, f32::INFINITY, f32::NAN);
        assert!(Vec3::from_array(out_nan.world_pos).is_finite());
        assert!(Quat::from_array(out_nan.world_rot).is_finite());
        assert_eq!(out_nan.world_pos, init_out.world_pos);
        assert_eq!(out_nan.world_rot, init_out.world_rot);

        let out_zero_dt = stabilizer.step(valid_head, 45.0, 30.0, 0.0);
        assert!(Vec3::from_array(out_zero_dt.world_pos).is_finite());
        assert!(Quat::from_array(out_zero_dt.world_rot).is_finite());
        assert_eq!(out_zero_dt.world_rot, init_out.world_rot);
        assert!(out_zero_dt.hide_local_head);
        assert!((out_zero_dt.near_clip_m - 0.05).abs() < 1e-6);
    }
}
