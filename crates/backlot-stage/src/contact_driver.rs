//! Declarative contact-driven pose/expression drivers and non-linear phase warping.

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use backlot_bridge::{resolve_bone_id, BonePoseOverride};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::corridor::CorridorContactTelemetry;

fn default_gain() -> f32 {
    1.0
}

fn sanitize_finite(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

/// Output channel driven on a target bone by a [`ContactDriverTargetSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactDriverChannel {
    RotXDeg,
    RotYDeg,
    RotZDeg,
    PosXMm,
    PosYMm,
    PosZMm,
    ExpressionWeight,
    /// Scale-safe per-axis local bone scale offset (additive to `1.0`, clamped `[0.25, 4.0]`).
    ScaleX,
    ScaleY,
    ScaleZ,
    /// Spring-bone velocity impulse injected into `ActorSpringBoneRuntime::step` (m/s).
    SpringImpulseX,
    SpringImpulseY,
    SpringImpulseZ,
}

/// Single bone/channel target driven by a [`ContactDriverSpec`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactDriverTargetSpec {
    pub bone: String,
    pub channel: ContactDriverChannel,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub curve: Vec<[f32; 2]>,
    #[serde(default)]
    pub scale_by: Option<String>,
    #[serde(default = "default_gain")]
    pub gain: f32,
    #[serde(default)]
    pub clamp: Option<[f32; 2]>,
    #[serde(default)]
    pub spring_freq_hz: Option<f32>,
    #[serde(default)]
    pub damping: Option<f32>,
}

/// Declarative contact driver mapping socket/part telemetry to bone pose overrides.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactDriverSpec {
    pub id: String,
    /// Optional scene role scope (e.g. `"receiver"` or `"initiator"`); `None` applies to all roles.
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub source_socket: Option<String>,
    #[serde(default)]
    pub source_part: Option<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub targets: Vec<ContactDriverTargetSpec>,
}

/// Evaluate a piecewise-linear driver curve `[x, y]` with endpoint clamping.
///
/// Returns `0.0` if `points` is empty or `x` is non-finite, and `points[0][1]`
/// (sanitized) if `points.len() == 1`.
pub fn eval_driver_curve(points: &[[f32; 2]], x: f32) -> f32 {
    if points.is_empty() || !x.is_finite() {
        return 0.0;
    }
    if points.len() == 1 {
        return sanitize_finite(points[0][1], 0.0);
    }

    let first_x = sanitize_finite(points[0][0], 0.0);
    let first_y = sanitize_finite(points[0][1], 0.0);
    if x <= first_x {
        return first_y;
    }

    let last = points[points.len() - 1];
    let last_x = sanitize_finite(last[0], first_x);
    let last_y = sanitize_finite(last[1], 0.0);
    if x >= last_x {
        return last_y;
    }

    for window in points.windows(2) {
        let x0 = sanitize_finite(window[0][0], 0.0);
        let y0 = sanitize_finite(window[0][1], 0.0);
        let x1 = sanitize_finite(window[1][0], x0);
        let y1 = sanitize_finite(window[1][1], y0);
        if x <= x1 {
            let dx = x1 - x0;
            if !dx.is_finite() || dx.abs() <= 1e-9 {
                return y0;
            }
            let t = ((x - x0) / dx).clamp(0.0, 1.0);
            return sanitize_finite(y0 + (y1 - y0) * t, 0.0);
        }
    }

    last_y
}

#[derive(Debug, Clone, Copy, Default)]
struct SpringState {
    y: f32,
    yd: f32,
}

#[derive(Debug, Clone, Copy, Default)]
struct BoneAccumulator {
    rot_deg: [f32; 3],
    has_rot: bool,
    pos_mm: [f32; 3],
    has_pos: bool,
    scale_delta: [f32; 3],
    has_scale: bool,
    expr_weight: f32,
    has_expr: bool,
}

/// Stateful runtime for evaluating [`ContactDriverSpec`]s with per-target
/// second-order spring smoothing.
#[derive(Debug, Clone, Default)]
pub struct ContactDriverRuntime {
    springs: BTreeMap<(String, usize), SpringState>,
}

impl ContactDriverRuntime {
    /// Create a new empty [`ContactDriverRuntime`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluate all `drivers` against current `corridors` and `part_contacts`
    /// telemetry over timestep `dt`, returning merged per-bone [`BonePoseOverride`]s.
    pub fn evaluate(
        &mut self,
        drivers: &[ContactDriverSpec],
        corridors: &BTreeMap<String, CorridorContactTelemetry>,
        part_contacts: &BTreeMap<String, (f32, f32)>,
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        self.evaluate_for_role_with_impulses(drivers, None, corridors, part_contacts, dt)
            .0
    }

    /// Evaluate role-filtered `drivers`, returning both merged [`BonePoseOverride`]s and
    /// spring-bone velocity impulses `(bone_id, Vec3)` for `ActorSpringBoneRuntime::step`.
    pub fn evaluate_for_role_with_impulses(
        &mut self,
        drivers: &[ContactDriverSpec],
        role_filter: Option<&str>,
        corridors: &BTreeMap<String, CorridorContactTelemetry>,
        part_contacts: &BTreeMap<String, (f32, f32)>,
        dt: f32,
    ) -> (Vec<BonePoseOverride>, Vec<(u16, Vec3)>) {
        let mut accumulators: BTreeMap<u16, BoneAccumulator> = BTreeMap::new();
        let mut impulses: BTreeMap<u16, Vec3> = BTreeMap::new();
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };

        for driver in drivers {
            if let (Some(req_role), Some(active_role)) = (driver.role.as_deref(), role_filter) {
                if !req_role.eq_ignore_ascii_case(active_role) {
                    continue;
                }
            }
            let corridor = driver
                .source_socket
                .as_deref()
                .and_then(|s| lookup_by_exact_or_suffix(corridors, s));
            let part_contact = driver
                .source_part
                .as_deref()
                .and_then(|s| lookup_by_exact_or_suffix(part_contacts, s).copied());

            let default_input = driver.inputs.first().map(String::as_str);

            for (target_idx, target) in driver.targets.iter().enumerate() {
                let source_channel = target.source.as_deref().or(default_input);
                let input_val = source_channel
                    .map(|ch| resolve_input_channel(ch, corridor, part_contact))
                    .unwrap_or(0.0);

                let mut value = if target.curve.is_empty() {
                    input_val
                } else {
                    eval_driver_curve(&target.curve, input_val)
                };

                if let Some(scale_channel) = target.scale_by.as_deref() {
                    let scale_val = resolve_input_channel(scale_channel, corridor, part_contact);
                    value *= scale_val;
                }

                let gain = sanitize_finite(target.gain, 1.0);
                value *= gain;

                if let Some([c0, c1]) = target.clamp {
                    if c0.is_finite() && c1.is_finite() {
                        let (lo, hi) = if c0 <= c1 { (c0, c1) } else { (c1, c0) };
                        value = value.clamp(lo, hi);
                    }
                }

                value = sanitize_finite(value, 0.0);

                if let Some(freq_hz) = target.spring_freq_hz {
                    if freq_hz.is_finite() && freq_hz > 0.0 {
                        let damping = target
                            .damping
                            .map(|d| sanitize_finite(d, 1.0).max(0.0))
                            .unwrap_or(1.0);
                        value = self
                            .step_spring(&driver.id, target_idx, value, freq_hz, damping, safe_dt);
                    }
                }

                let bone_id = resolve_bone_id(&target.bone);
                match target.channel {
                    ContactDriverChannel::SpringImpulseX => {
                        impulses.entry(bone_id).or_insert(Vec3::ZERO).x += value;
                        continue;
                    }
                    ContactDriverChannel::SpringImpulseY => {
                        impulses.entry(bone_id).or_insert(Vec3::ZERO).y += value;
                        continue;
                    }
                    ContactDriverChannel::SpringImpulseZ => {
                        impulses.entry(bone_id).or_insert(Vec3::ZERO).z += value;
                        continue;
                    }
                    _ => {}
                }
                let acc = accumulators.entry(bone_id).or_default();
                match target.channel {
                    ContactDriverChannel::RotXDeg => {
                        acc.rot_deg[0] += value;
                        acc.has_rot = true;
                    }
                    ContactDriverChannel::RotYDeg => {
                        acc.rot_deg[1] += value;
                        acc.has_rot = true;
                    }
                    ContactDriverChannel::RotZDeg => {
                        acc.rot_deg[2] += value;
                        acc.has_rot = true;
                    }
                    ContactDriverChannel::PosXMm => {
                        acc.pos_mm[0] += value;
                        acc.has_pos = true;
                    }
                    ContactDriverChannel::PosYMm => {
                        acc.pos_mm[1] += value;
                        acc.has_pos = true;
                    }
                    ContactDriverChannel::PosZMm => {
                        acc.pos_mm[2] += value;
                        acc.has_pos = true;
                    }
                    ContactDriverChannel::ScaleX => {
                        acc.scale_delta[0] += value;
                        acc.has_scale = true;
                    }
                    ContactDriverChannel::ScaleY => {
                        acc.scale_delta[1] += value;
                        acc.has_scale = true;
                    }
                    ContactDriverChannel::ScaleZ => {
                        acc.scale_delta[2] += value;
                        acc.has_scale = true;
                    }
                    ContactDriverChannel::ExpressionWeight => {
                        acc.expr_weight += value;
                        acc.has_expr = true;
                    }
                    ContactDriverChannel::SpringImpulseX
                    | ContactDriverChannel::SpringImpulseY
                    | ContactDriverChannel::SpringImpulseZ => {}
                }
            }
        }

        let overrides = accumulators
            .into_iter()
            .map(|(bone_id, acc)| {
                let local_translation = acc.has_pos.then_some([
                    sanitize_finite(acc.pos_mm[0] * 0.001, 0.0),
                    sanitize_finite(acc.pos_mm[1] * 0.001, 0.0),
                    sanitize_finite(acc.pos_mm[2] * 0.001, 0.0),
                ]);
                let local_rotation = acc.has_rot.then(|| {
                    let q = Quat::from_euler(
                        EulerRot::XYZ,
                        sanitize_finite(acc.rot_deg[0], 0.0).to_radians(),
                        sanitize_finite(acc.rot_deg[1], 0.0).to_radians(),
                        sanitize_finite(acc.rot_deg[2], 0.0).to_radians(),
                    );
                    if q.is_finite() {
                        q.normalize().to_array()
                    } else {
                        Quat::IDENTITY.to_array()
                    }
                });
                let local_scale = acc.has_scale.then(|| {
                    BonePoseOverride::sanitize_scale([
                        1.0 + acc.scale_delta[0],
                        1.0 + acc.scale_delta[1],
                        1.0 + acc.scale_delta[2],
                    ])
                });
                let weight = if acc.has_expr {
                    sanitize_finite(acc.expr_weight, 0.0).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                BonePoseOverride {
                    bone_id,
                    local_translation,
                    local_rotation,
                    local_scale,
                    weight,
                }
            })
            .collect();

        let impulse_vec: Vec<(u16, Vec3)> = impulses
            .into_iter()
            .filter(|(_, v)| v.is_finite() && v.length_squared() > 1e-8)
            .collect();
        (overrides, impulse_vec)
    }

    fn step_spring(
        &mut self,
        driver_id: &str,
        target_idx: usize,
        target_val: f32,
        freq_hz: f32,
        damping: f32,
        dt: f32,
    ) -> f32 {
        let key = (driver_id.to_string(), target_idx);
        let state = self.springs.entry(key).or_default();
        if dt <= 0.0 {
            return sanitize_finite(state.y, 0.0);
        }

        // Implicit Euler integration for unconditional stability across any dt / freq_hz.
        let omega = TAU * freq_hz;
        let denom = 1.0 + 2.0 * damping * omega * dt + omega * omega * dt * dt;
        if !denom.is_finite() || denom <= 1e-9 {
            *state = SpringState::default();
            return 0.0;
        }
        let yd_next = (state.yd + dt * omega * omega * (target_val - state.y)) / denom;
        let y_next = state.y + dt * yd_next;
        if y_next.is_finite() && yd_next.is_finite() {
            state.y = y_next;
            state.yd = yd_next;
            y_next
        } else {
            *state = SpringState::default();
            0.0
        }
    }
}

fn lookup_by_exact_or_suffix<'a, V>(map: &'a BTreeMap<String, V>, query: &str) -> Option<&'a V> {
    if let Some(exact) = map.get(query) {
        return Some(exact);
    }
    let query_suffix = query.rsplit_once(':').map(|(_, s)| s).unwrap_or(query);
    for (key, val) in map {
        let key_suffix = key.rsplit_once(':').map(|(_, s)| s).unwrap_or(key);
        if key == query_suffix || key_suffix == query || key_suffix == query_suffix {
            return Some(val);
        }
    }
    None
}

fn resolve_input_channel(
    channel: &str,
    corridor: Option<&CorridorContactTelemetry>,
    part_contact: Option<(f32, f32)>,
) -> f32 {
    let raw = match channel {
        "depth_m" => corridor.map(|c| c.depth_m).unwrap_or(0.0),
        "normalized_depth" => corridor.map(|c| c.normalized_depth).unwrap_or(0.0),
        "radial_strain" => corridor.map(|c| c.radial_strain).unwrap_or(0.0),
        "radial_offset_x" => corridor.map(|c| c.radial_offset_m[0]).unwrap_or(0.0),
        "radial_offset_x_pos" => corridor
            .map(|c| c.radial_offset_m[0].max(0.0))
            .unwrap_or(0.0),
        "radial_offset_x_neg" => corridor
            .map(|c| (-c.radial_offset_m[0]).max(0.0))
            .unwrap_or(0.0),
        "radial_offset_z" => corridor.map(|c| c.radial_offset_m[1]).unwrap_or(0.0),
        "radial_offset_z_pos" => corridor
            .map(|c| c.radial_offset_m[1].max(0.0))
            .unwrap_or(0.0),
        "radial_offset_z_neg" => corridor
            .map(|c| (-c.radial_offset_m[1]).max(0.0))
            .unwrap_or(0.0),
        "axial_velocity_mps" => corridor.map(|c| c.axial_velocity_mps).unwrap_or(0.0),
        "penetration_mm" => part_contact.map(|p| p.0).unwrap_or(0.0),
        "impact_velocity_mps" => part_contact.map(|p| p.1).unwrap_or(0.0),
        _ => 0.0,
    };
    sanitize_finite(raw, 0.0)
}

/// Non-linear phase-warping profile for cyclic motion modulation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhaseWarpProfile {
    #[default]
    Linear,
    SnapApex,
    HeavyImpact,
    BeatSynced,
}

impl PhaseWarpProfile {
    /// Parse a snake_case profile name into [`PhaseWarpProfile`].
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "linear" => Some(Self::Linear),
            "snap_apex" => Some(Self::SnapApex),
            "heavy_impact" => Some(Self::HeavyImpact),
            "beat_synced" => Some(Self::BeatSynced),
            _ => None,
        }
    }

    /// Decode a numeric profile identifier into [`PhaseWarpProfile`].
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Linear),
            1 => Some(Self::SnapApex),
            2 => Some(Self::HeavyImpact),
            3 => Some(Self::BeatSynced),
            _ => None,
        }
    }

    /// Encode this [`PhaseWarpProfile`] as its numeric identifier.
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Linear => 0,
            Self::SnapApex => 1,
            Self::HeavyImpact => 2,
            Self::BeatSynced => 3,
        }
    }
}

/// Apply a smooth `C1`, strictly monotonic `[0, 1] -> [0, 1]` phase warp
/// blended linearly by `intensity.clamp(0.0, 1.0)`.
pub fn warp_phase(u: f32, profile: PhaseWarpProfile, intensity: f32) -> f32 {
    if !u.is_finite() {
        return 0.0;
    }
    let u = u.clamp(0.0, 1.0);
    if u == 0.0 {
        return 0.0;
    }
    if u == 1.0 {
        return 1.0;
    }

    let alpha = if intensity.is_finite() {
        intensity.clamp(0.0, 1.0)
    } else {
        0.0
    };

    const K: f32 = 0.65;
    let warped = match profile {
        PhaseWarpProfile::Linear => u,
        PhaseWarpProfile::SnapApex => u - K * (TAU * u).sin() / TAU,
        PhaseWarpProfile::HeavyImpact => u + K * (1.0 - (TAU * u).cos()) / TAU,
        PhaseWarpProfile::BeatSynced => u - K * (2.0 * TAU * u).sin() / (2.0 * TAU),
    };

    let blended = u + alpha * (warped - u);
    sanitize_finite(blended, u).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eval_driver_curve_handles_empty_single_and_piecewise() {
        assert_eq!(eval_driver_curve(&[], 0.5), 0.0);
        assert_eq!(eval_driver_curve(&[[0.2, 7.5]], 0.0), 7.5);
        assert_eq!(eval_driver_curve(&[[0.2, 7.5]], 10.0), 7.5);

        let curve = [[0.0, 0.0], [0.5, 10.0], [1.0, 30.0]];
        assert_eq!(eval_driver_curve(&curve, -1.0), 0.0);
        assert!((eval_driver_curve(&curve, 0.25) - 5.0).abs() < 1e-5);
        assert!((eval_driver_curve(&curve, 0.75) - 20.0).abs() < 1e-5);
        assert_eq!(eval_driver_curve(&curve, 2.0), 30.0);
    }

    #[test]
    fn oral_jaw_opening_and_asymmetric_cheek_bulge() {
        let driver = ContactDriverSpec {
            id: "oral_contact".to_string(),
            role: None,
            source_socket: Some("framework:oral_cavity".to_string()),
            source_part: None,
            inputs: vec!["normalized_depth".to_string()],
            targets: vec![
                ContactDriverTargetSpec {
                    bone: "FACIAL_jaw".to_string(),
                    channel: ContactDriverChannel::RotXDeg,
                    source: Some("normalized_depth".to_string()),
                    curve: vec![[0.0, 0.0], [0.2, 18.0], [1.0, 32.0]],
                    scale_by: Some("radial_strain".to_string()),
                    gain: 1.0,
                    clamp: Some([0.0, 45.0]),
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "FACIAL_L_Cheek".to_string(),
                    channel: ContactDriverChannel::PosXMm,
                    source: Some("radial_offset_x_pos".to_string()),
                    curve: vec![[0.0, 0.0], [0.02, 12.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "FACIAL_R_Cheek".to_string(),
                    channel: ContactDriverChannel::PosXMm,
                    source: Some("radial_offset_x_neg".to_string()),
                    curve: vec![[0.0, 0.0], [0.02, 12.0]],
                    scale_by: None,
                    gain: -1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
            ],
        };

        let mut corridors = BTreeMap::new();
        // Match via suffix ("oral_cavity" matches "framework:oral_cavity").
        corridors.insert(
            "oral_cavity".to_string(),
            CorridorContactTelemetry {
                depth_m: 0.08,
                normalized_depth: 0.6,
                radial_offset_m: [0.01, 0.0],
                radial_strain: 1.25,
                axial_velocity_mps: 0.3,
                entry_contact: true,
            },
        );

        let mut runtime = ContactDriverRuntime::new();
        let overrides = runtime.evaluate(&[driver], &corridors, &BTreeMap::new(), 1.0 / 60.0);

        let jaw_id = resolve_bone_id("FACIAL_jaw");
        let l_cheek_id = resolve_bone_id("FACIAL_L_Cheek");
        let r_cheek_id = resolve_bone_id("FACIAL_R_Cheek");

        let jaw = overrides.iter().find(|o| o.bone_id == jaw_id).unwrap();
        let expected_jaw_deg: f32 = (18.0 + (32.0 - 18.0) * 0.5) * 1.25; // 25.0 * 1.25 = 31.25 deg
        let expected_rot = Quat::from_euler(EulerRot::XYZ, expected_jaw_deg.to_radians(), 0.0, 0.0);
        let actual_rot = Quat::from_array(jaw.local_rotation.unwrap());
        assert!(actual_rot.angle_between(expected_rot) < 1e-4);

        let l_cheek = overrides.iter().find(|o| o.bone_id == l_cheek_id).unwrap();
        let r_cheek = overrides.iter().find(|o| o.bone_id == r_cheek_id).unwrap();
        // radial_offset_x = +0.01 -> +6mm on left cheek, 0mm on right cheek.
        assert!((l_cheek.local_translation.unwrap()[0] - 0.006).abs() < 1e-5);
        assert!(r_cheek.local_translation.unwrap()[0].abs() < 1e-6);
    }

    #[test]
    fn belly_impact_recoil_with_spring_smoothing() {
        let driver = ContactDriverSpec {
            id: "belly_recoil".to_string(),
            role: None,
            source_socket: None,
            source_part: Some("actor_b:belly".to_string()),
            inputs: vec!["penetration_mm".to_string()],
            targets: vec![
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine1".to_string(),
                    channel: ContactDriverChannel::PosYMm,
                    source: Some("penetration_mm".to_string()),
                    curve: vec![[0.0, 0.0], [20.0, 15.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: Some([0.0, 25.0]),
                    spring_freq_hz: Some(6.0),
                    damping: Some(0.55),
                },
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine1".to_string(),
                    channel: ContactDriverChannel::RotXDeg,
                    source: Some("impact_velocity_mps".to_string()),
                    curve: vec![[0.0, 0.0], [2.0, 8.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: Some(6.0),
                    damping: Some(0.55),
                },
            ],
        };

        let mut part_contacts = BTreeMap::new();
        part_contacts.insert("belly".to_string(), (20.0, 1.5));

        let mut runtime = ContactDriverRuntime::new();
        let dt = 1.0 / 60.0;
        let mut y_samples = Vec::with_capacity(60);
        let spine_id = resolve_bone_id("SKEL_Spine1");

        for _ in 0..60 {
            let overrides = runtime.evaluate(
                std::slice::from_ref(&driver),
                &BTreeMap::new(),
                &part_contacts,
                dt,
            );
            assert_eq!(overrides.len(), 1);
            assert_eq!(overrides[0].bone_id, spine_id);
            assert!(overrides[0].local_translation.is_some());
            assert!(overrides[0].local_rotation.is_some());
            y_samples.push(overrides[0].local_translation.unwrap()[1]);
        }

        // Smoothly ramps from near-zero and settles close to 15mm (0.015m).
        assert!(y_samples[0] > 0.0 && y_samples[0] < 0.015);
        let final_y = *y_samples.last().unwrap();
        assert!((final_y - 0.015).abs() < 0.002);
    }

    #[test]
    fn phase_warp_monotonicity_and_endpoints_for_all_profiles() {
        let profiles = [
            PhaseWarpProfile::Linear,
            PhaseWarpProfile::SnapApex,
            PhaseWarpProfile::HeavyImpact,
            PhaseWarpProfile::BeatSynced,
        ];
        let intensities = [0.0_f32, 0.5, 1.0];
        let n = 1000;

        for (idx, &profile) in profiles.iter().enumerate() {
            assert_eq!(PhaseWarpProfile::from_u8(profile.as_u8()), Some(profile));
            assert_eq!(profile.as_u8() as usize, idx);

            for &intensity in &intensities {
                assert_eq!(warp_phase(0.0, profile, intensity), 0.0);
                assert_eq!(warp_phase(1.0, profile, intensity), 1.0);

                let mut prev = -1.0_f32;
                for i in 0..=n {
                    let u = i as f32 / n as f32;
                    let w = warp_phase(u, profile, intensity);
                    assert!(w.is_finite() && (0.0..=1.0).contains(&w));
                    assert!(
                        w >= prev,
                        "non-monotonic at profile={profile:?} intensity={intensity} u={u}: prev={prev} w={w}"
                    );
                    prev = w;
                }
            }
        }

        assert_eq!(
            PhaseWarpProfile::from_name("linear"),
            Some(PhaseWarpProfile::Linear)
        );
        assert_eq!(
            PhaseWarpProfile::from_name("snap_apex"),
            Some(PhaseWarpProfile::SnapApex)
        );
        assert_eq!(
            PhaseWarpProfile::from_name("heavy_impact"),
            Some(PhaseWarpProfile::HeavyImpact)
        );
        assert_eq!(
            PhaseWarpProfile::from_name("beat_synced"),
            Some(PhaseWarpProfile::BeatSynced)
        );
        assert_eq!(PhaseWarpProfile::from_name("unknown"), None);
        assert_eq!(PhaseWarpProfile::from_u8(99), None);
    }
}
