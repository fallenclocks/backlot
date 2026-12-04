//! First-person camera horizon stabilization and clamped free-look blending.
//!
//! Uses `z_up_rh` coordinates (`-Y` forward, `+Z` up, `+X` left, `-X` right).

use std::f32::consts::PI;

use backlot_bridge::TransformPod;
use glam::{Quat, Vec3};

const FREE_LOOK_SMOOTH_HZ: f32 = 12.0;
const POSITION_TELEPORT_SNAP_SQ_M: f32 = 4.0;

/// Configuration for [`FirstPersonStabilizer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FirstPersonStabilizerConfig {
    pub horizon_cutoff_hz: f32,
    /// Optional low-pass cutoff (Hz) for head world-translation smoothing (`None` disables smoothing).
    pub position_cutoff_hz: Option<f32>,
    pub max_free_look_yaw_deg: f32,
    pub max_free_look_pitch_deg: f32,
    pub hide_local_head: bool,
    pub near_clip_m: f32,
}

impl Default for FirstPersonStabilizerConfig {
    fn default() -> Self {
        Self {
            horizon_cutoff_hz: 1.2,
            position_cutoff_hz: None,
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

        let prev_yaw = self.initialized.then_some(self.last_yaw_rot);
        let (q_yaw, q_horizon) = decompose_yaw_and_horizon(head_rot, prev_yaw);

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
            if let Some(pos_hz) = self
                .config
                .position_cutoff_hz
                .filter(|hz| hz.is_finite() && *hz > 1e-6)
            {
                let delta_sq = (head_pos - self.last_pos).length_squared();
                if !delta_sq.is_finite() || delta_sq > POSITION_TELEPORT_SNAP_SQ_M {
                    self.last_pos = head_pos;
                } else {
                    let pos_alpha = low_pass_alpha(pos_hz, dt);
                    self.last_pos = self.last_pos.lerp(head_pos, pos_alpha);
                }
            } else {
                self.last_pos = head_pos;
            }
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
        // Apply free-look yaw around world +Z (horizon pan, never tilted head-local Z)
        // and free-look pitch around camera-local +X.
        let free_look_yaw = Quat::from_rotation_z(self.free_look_yaw_deg.to_radians());
        let free_look_pitch = Quat::from_rotation_x(self.free_look_pitch_deg.to_radians());
        let world_rot = sanitize_quat(free_look_yaw * stabilized_head * free_look_pitch);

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

/// Gimbal-free quaternion twist-swing decomposition around world `+Z`:
/// `rot = q_yaw * q_horizon`, where `q_yaw` is pure rotation around world `+Z`
/// and `q_horizon` is the residual tilt/swing.
///
/// Unlike projecting `fwd = rot * -Y` onto XY (which flips 180° at ±90° pitch in supine/prone
/// poses), quaternion Z-twist projection `(0, 0, q.z, q.w)` stays non-degenerate through ±90°
/// pitch, and falls back smoothly via horizontal left/up vector projection or `prev_yaw` near
/// full 180° inversion.
fn decompose_yaw_and_horizon(rot: Quat, prev_yaw: Option<Quat>) -> (Quat, Quat) {
    let q = sanitize_quat(rot);
    let twist_raw = Quat::from_xyzw(0.0, 0.0, q.z, q.w);
    let mut q_yaw = if twist_raw.is_finite() && twist_raw.length_squared() > 1e-6 {
        twist_raw.normalize()
    } else {
        // Fallback near exact 180° inversion: project head local +X (left) or +Z (up) onto XY.
        let head_left = q * Vec3::X;
        let flat_left = Vec3::new(head_left.x, head_left.y, 0.0);
        if flat_left.is_finite() && flat_left.length_squared() > 1e-6 {
            let yaw = flat_left.y.atan2(flat_left.x);
            Quat::from_rotation_z(yaw).normalize()
        } else {
            let head_up = q * Vec3::Z;
            let flat_up = Vec3::new(head_up.x, head_up.y, 0.0);
            if flat_up.is_finite() && flat_up.length_squared() > 1e-6 {
                let yaw = flat_up.y.atan2(flat_up.x) + std::f32::consts::FRAC_PI_2;
                Quat::from_rotation_z(yaw).normalize()
            } else {
                prev_yaw.unwrap_or(Quat::IDENTITY)
            }
        }
    };

    if let Some(prev) = prev_yaw {
        if q_yaw.dot(prev) < 0.0 {
            q_yaw = -q_yaw;
        }
    } else if q_yaw.w < 0.0 {
        q_yaw = -q_yaw;
    }

    let q_horizon = sanitize_quat(q_yaw.inverse() * q);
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

    #[test]
    fn supine_and_prone_pitch_through_90_deg_has_zero_180_snap() {
        let dt = 1.0 / 60.0;

        // Supine sweep: +75 deg -> +105 deg (passing directly through +90 deg zenith)
        // with non-zero heading yaw.
        let mut supine = FirstPersonStabilizer::default();
        let yaw = Quat::from_rotation_z(0.65);
        let mut prev_rot: Option<Quat> = None;
        for step in 0..=60 {
            let pitch_deg = 75.0 + 0.5 * step as f32;
            let head_rot = (yaw * Quat::from_rotation_x(pitch_deg.to_radians())).normalize();
            let head = TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.25), head_rot);
            let out = supine.step(head, 0.0, 0.0, dt);
            let cur_rot = Quat::from_array(out.world_rot);
            assert!(cur_rot.is_finite());
            if let Some(prev) = prev_rot {
                let step_deg = prev.angle_between(cur_rot).to_degrees();
                assert!(
                    step_deg < 3.0,
                    "supine step {step} (pitch {pitch_deg} deg) snapped by {step_deg:.2} deg"
                );
            }
            prev_rot = Some(cur_rot);
        }

        // Prone sweep: -75 deg -> -105 deg (passing directly through -90 deg nadir)
        let mut prone = FirstPersonStabilizer::default();
        let mut prev_prone: Option<Quat> = None;
        for step in 0..=60 {
            let pitch_deg = -75.0 - 0.5 * step as f32;
            let head_rot = (yaw * Quat::from_rotation_x(pitch_deg.to_radians())).normalize();
            let head = TransformPod::from_glam(Vec3::new(0.0, 0.0, 0.20), head_rot);
            let out = prone.step(head, 0.0, 0.0, dt);
            let cur_rot = Quat::from_array(out.world_rot);
            if let Some(prev) = prev_prone {
                let step_deg = prev.angle_between(cur_rot).to_degrees();
                assert!(
                    step_deg < 3.0,
                    "prone step {step} (pitch {pitch_deg} deg) snapped by {step_deg:.2} deg"
                );
            }
            prev_prone = Some(cur_rot);
        }
    }

    #[test]
    fn free_look_yaw_rotates_around_world_z_and_position_smoothing_attenuates_jitter() {
        let mut stabilizer = FirstPersonStabilizer::new(FirstPersonStabilizerConfig {
            position_cutoff_hz: Some(2.0),
            ..Default::default()
        });
        let dt = 1.0 / 60.0;
        // Head pitched 60 deg upward (tilted head-local Z differs strongly from world +Z).
        let pitched_head_rot = Quat::from_rotation_x(60.0_f32.to_radians());
        let mut last_out = stabilizer.step(
            TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.6), pitched_head_rot),
            30.0,
            0.0,
            dt,
        );
        let mut max_pos_z_dev = 0.0_f32;
        for step in 1..240 {
            let t = step as f32 * dt;
            let jitter_z = 0.04 * (2.0 * PI * 8.0 * t).sin();
            last_out = stabilizer.step(
                TransformPod::from_glam(Vec3::new(0.0, 0.0, 1.6 + jitter_z), pitched_head_rot),
                30.0,
                0.0,
                dt,
            );
            if step >= 60 {
                max_pos_z_dev = max_pos_z_dev.max((last_out.world_pos[2] - 1.6).abs());
            }
        }
        // World-Z free-look yaw on a 60 deg pitched head must equal RotZ(30deg) * RotX(60deg).
        let expected_rot =
            (Quat::from_rotation_z(30.0_f32.to_radians()) * pitched_head_rot).normalize();
        let actual_rot = Quat::from_array(last_out.world_rot);
        assert!(
            actual_rot.angle_between(expected_rot).to_degrees() < 0.5,
            "expected world-Z free-look yaw: diff = {:.2} deg",
            actual_rot.angle_between(expected_rot).to_degrees()
        );
        // 8 Hz position jitter with 2 Hz cutoff must be strongly attenuated (< 50% of 0.04m).
        assert!(
            max_pos_z_dev < 0.02,
            "expected head position jitter attenuation, got peak dev {max_pos_z_dev:.4} m"
        );
    }
}
