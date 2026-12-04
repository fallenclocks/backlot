//! Declarative contact-driven pose/expression drivers and non-linear phase warping.

use std::collections::BTreeMap;
use std::f32::consts::TAU;

use backlot_bridge::{resolve_bone_id, BonePoseOverride};
use glam::{EulerRot, Quat};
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

/// Output channel driven on a target bone or facial expression by a [`ContactDriverTargetSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContactDriverChannel {
    RotXDeg,
    RotYDeg,
    RotZDeg,
    PosXMm,
    PosYMm,
    PosZMm,
    ScaleX,
    ScaleY,
    ScaleZ,
    ScaleUniform,
    ExpressionWeight,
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

/// Declarative contact driver mapping socket/part telemetry to bone pose overrides
/// and facial expression weights, optionally scoped to a specific scene role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactDriverSpec {
    pub id: String,
    /// Optional scene role slot (`"initiator"`, `"target"`, `"receiver"`, etc.).
    /// When set, this driver evaluates strictly for the matching role so actors never clobber each other.
    #[serde(default)]
    pub target_role: Option<String>,
    #[serde(default)]
    pub source_socket: Option<String>,
    #[serde(default)]
    pub source_part: Option<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    pub targets: Vec<ContactDriverTargetSpec>,
}

/// Complete output of evaluating contact drivers for an actor: bone pose overrides
/// (`local_translation`, `local_rotation`, `local_scale`) separated cleanly from facial
/// `expression_weights` so `ExpressionWeight` never corrupts `BonePoseOverride::weight`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactDriverEvalOutput {
    pub bone_overrides: Vec<BonePoseOverride>,
    pub expression_weights: Vec<(String, f32)>,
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
}

/// Stateful runtime for evaluating [`ContactDriverSpec`]s with per-role, per-target
/// second-order spring smoothing.
#[derive(Debug, Clone, Default)]
pub struct ContactDriverRuntime {
    springs: BTreeMap<(String, String, usize), SpringState>,
}

impl ContactDriverRuntime {
    /// Create a new empty [`ContactDriverRuntime`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Evaluate all unscoped/matching `drivers` against current `corridors` and `part_contacts`
    /// telemetry over timestep `dt`, returning merged per-bone [`BonePoseOverride`]s.
    pub fn evaluate(
        &mut self,
        drivers: &[ContactDriverSpec],
        corridors: &BTreeMap<String, CorridorContactTelemetry>,
        part_contacts: &BTreeMap<String, (f32, f32)>,
        dt: f32,
    ) -> Vec<BonePoseOverride> {
        self.evaluate_for_role(None, drivers, corridors, part_contacts, dt)
            .bone_overrides
    }

    /// Evaluate all `drivers` matching `role` (or unscoped drivers with `target_role == None`)
    /// returning bone pose overrides separately from facial `expression_weights` and skipping
    /// idle drivers when no source contact is active and springs are settled.
    pub fn evaluate_for_role(
        &mut self,
        role: Option<&str>,
        drivers: &[ContactDriverSpec],
        corridors: &BTreeMap<String, CorridorContactTelemetry>,
        part_contacts: &BTreeMap<String, (f32, f32)>,
        dt: f32,
    ) -> ContactDriverEvalOutput {
        let mut accumulators: BTreeMap<u16, BoneAccumulator> = BTreeMap::new();
        let mut expr_map: BTreeMap<String, f32> = BTreeMap::new();
        let safe_dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let role_key = role.unwrap_or("");

        for driver in drivers {
            if let Some(required_role) = driver.target_role.as_deref() {
                if role != Some(required_role) {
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
                .and_then(|s| lookup_part_contact(part_contacts, s).copied());

            let has_source_contact = corridor.is_some()
                || part_contact.is_some_and(|(pen, vel)| pen > 1e-4 || vel.abs() > 1e-4);

            // Check whether any spring target on this driver still holds residual energy or has
            // a deliberate non-zero resting curve baseline at input `0.0`.
            let has_active_spring = !has_source_contact
                && driver.targets.iter().enumerate().any(|(idx, _)| {
                    self.springs
                        .get(&(role_key.to_string(), driver.id.clone(), idx))
                        .is_some_and(|st| st.y.abs() > 1e-4 || st.yd.abs() > 1e-4)
                });
            let has_nonzero_baseline = !has_source_contact
                && driver.targets.iter().any(|t| {
                    !t.curve.is_empty()
                        && t.scale_by.is_none()
                        && (eval_driver_curve(&t.curve, 0.0) * sanitize_finite(t.gain, 1.0)).abs()
                            > 1e-4
                });

            if !has_source_contact && !has_active_spring && !has_nonzero_baseline {
                continue;
            }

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
                        value = self.step_spring(
                            role_key,
                            &driver.id,
                            target_idx,
                            value,
                            freq_hz,
                            damping,
                            safe_dt,
                        );
                    }
                }

                if target.channel == ContactDriverChannel::ExpressionWeight {
                    let entry = expr_map.entry(target.bone.clone()).or_insert(0.0);
                    *entry = (*entry + value).clamp(0.0, 1.0);
                    continue;
                }

                let bone_id = resolve_bone_id(&target.bone);
                let is_facial_bone = crate::facial::is_facial_bone_name(&target.bone);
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
                        if !is_facial_bone {
                            acc.scale_delta[0] += value;
                            acc.has_scale = true;
                        }
                    }
                    ContactDriverChannel::ScaleY => {
                        if !is_facial_bone {
                            acc.scale_delta[1] += value;
                            acc.has_scale = true;
                        }
                    }
                    ContactDriverChannel::ScaleZ => {
                        if !is_facial_bone {
                            acc.scale_delta[2] += value;
                            acc.has_scale = true;
                        }
                    }
                    ContactDriverChannel::ScaleUniform => {
                        if !is_facial_bone {
                            acc.scale_delta[0] += value;
                            acc.scale_delta[1] += value;
                            acc.scale_delta[2] += value;
                            acc.has_scale = true;
                        }
                    }
                    ContactDriverChannel::ExpressionWeight => unreachable!(),
                }
            }
        }

        let bone_overrides = accumulators
            .into_iter()
            .filter_map(|(bone_id, acc)| {
                if !acc.has_pos && !acc.has_rot && !acc.has_scale {
                    return None;
                }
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
                let local_scale = acc.has_scale.then_some([
                    (1.0 + sanitize_finite(acc.scale_delta[0], 0.0)).clamp(0.25, 3.0),
                    (1.0 + sanitize_finite(acc.scale_delta[1], 0.0)).clamp(0.25, 3.0),
                    (1.0 + sanitize_finite(acc.scale_delta[2], 0.0)).clamp(0.25, 3.0),
                ]);
                Some(BonePoseOverride {
                    bone_id,
                    local_translation,
                    local_rotation,
                    local_scale,
                    weight: 1.0,
                })
            })
            .collect();

        let expression_weights = expr_map
            .into_iter()
            .filter(|(_, w)| w.is_finite() && *w > 1e-4)
            .collect();

        ContactDriverEvalOutput {
            bone_overrides,
            expression_weights,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn step_spring(
        &mut self,
        role_key: &str,
        driver_id: &str,
        target_idx: usize,
        target_val: f32,
        freq_hz: f32,
        damping: f32,
        dt: f32,
    ) -> f32 {
        let key = (role_key.to_string(), driver_id.to_string(), target_idx);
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

fn lookup_part_contact<'a, V>(map: &'a BTreeMap<String, V>, query: &str) -> Option<&'a V> {
    if let Some(exact) = map.get(query) {
        return Some(exact);
    }
    if let Some((a, b)) = query.split_once(':') {
        let a_is_part = crate::body_proxy::CANONICAL_BODY_PROXY_PARTS.contains(&a);
        let b_is_part = crate::body_proxy::CANONICAL_BODY_PROXY_PARTS.contains(&b);
        if a_is_part && b_is_part {
            // Explicit `part_a:part_b` pair: match only the exact or swapped pair,
            // never stripping `part_a:` into a bare suffix that would collide with unrelated pairs.
            for (key, val) in map {
                if let Some((ka, kb)) = key.split_once(':') {
                    if (ka == a && kb == b) || (ka == b && kb == a) {
                        return Some(val);
                    }
                }
            }
            return None;
        }
        // Role-prefixed query such as `"actor_b:belly"` -> look up the part name `b`.
        return lookup_part_contact(map, b);
    }
    for (key, val) in map {
        if let Some((ka, kb)) = key.split_once(':') {
            if ka == query || kb == query {
                return Some(val);
            }
        }
    }
    None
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

/// Canonical telemetry input channel names supported by [`ContactDriverRuntime`].
pub const VALID_CONTACT_DRIVER_INPUT_CHANNELS: &[&str] = &[
    "depth_m",
    "normalized_depth",
    "radial_strain",
    "anticipated_radial_strain",
    "effective_probe_radius_m",
    "effective_probe_radius_mm",
    "radial_offset_x",
    "radial_offset_x_pos",
    "radial_offset_x_neg",
    "radial_offset_z",
    "radial_offset_z_pos",
    "radial_offset_z_neg",
    "axial_velocity_mps",
    "smoothed_axial_vel_mps",
    "sliding_speed_mps",
    "stroke_drag_mm",
    "follow_through_mm",
    "grip_offset_mm",
    "rub_intensity",
    "impact_impulse",
    "deep_bulge_factor",
    "penetration_mm",
    "impact_velocity_mps",
];

fn resolve_input_channel(
    channel: &str,
    corridor: Option<&CorridorContactTelemetry>,
    part_contact: Option<(f32, f32)>,
) -> f32 {
    let raw = match channel {
        "depth_m" => corridor.map(|c| c.depth_m).unwrap_or(0.0),
        "normalized_depth" => corridor.map(|c| c.normalized_depth).unwrap_or(0.0),
        "radial_strain" => corridor.map(|c| c.radial_strain).unwrap_or(0.0),
        "anticipated_radial_strain" => corridor
            .map(|c| c.anticipated_radial_strain)
            .unwrap_or(0.0),
        "effective_probe_radius_m" => corridor
            .map(|c| c.effective_probe_radius_m)
            .unwrap_or(0.0),
        "effective_probe_radius_mm" => corridor
            .map(|c| c.effective_probe_radius_m * 1000.0)
            .unwrap_or(0.0),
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
        "smoothed_axial_vel_mps" => corridor.map(|c| c.smoothed_axial_vel_mps).unwrap_or(0.0),
        "sliding_speed_mps" => corridor
            .map(|c| {
                if c.is_sliding {
                    c.smoothed_axial_vel_mps.abs()
                } else {
                    0.0
                }
            })
            .unwrap_or(0.0),
        "stroke_drag_mm" => corridor.map(|c| c.stroke_drag_m * 1000.0).unwrap_or(0.0),
        "follow_through_mm" => corridor.map(|c| c.follow_through_m * 1000.0).unwrap_or(0.0),
        "grip_offset_mm" => corridor
            .map(|c| (c.stroke_drag_m + c.follow_through_m) * 1000.0)
            .unwrap_or(0.0),
        "rub_intensity" => corridor.map(|c| c.rub_intensity).unwrap_or(0.0),
        "impact_impulse" => corridor.map(|c| c.impact_impulse).unwrap_or(0.0),
        "deep_bulge_factor" => corridor.map(|c| c.deep_bulge_factor).unwrap_or(0.0),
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
            target_role: None,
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
                effective_probe_radius_m: 0.045,
                anticipated_radial_strain: 1.25,
                ..CorridorContactTelemetry::default()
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
            target_role: None,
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

    #[test]
    fn scale_channels_role_scoping_expression_separation_and_idle_skip() {
        let receiver_driver = ContactDriverSpec {
            id: "receiver_squash".into(),
            target_role: Some("receiver".into()),
            source_socket: None,
            source_part: Some("chest".into()),
            inputs: vec!["penetration_mm".into()],
            targets: vec![
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine3".into(),
                    channel: ContactDriverChannel::ScaleX,
                    source: Some("penetration_mm".into()),
                    curve: vec![[0.0, 0.0], [20.0, 0.12]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine3".into(),
                    channel: ContactDriverChannel::ScaleY,
                    source: Some("penetration_mm".into()),
                    curve: vec![[0.0, 0.0], [20.0, -0.15]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine3".into(),
                    channel: ContactDriverChannel::PosYMm,
                    source: Some("penetration_mm".into()),
                    curve: vec![[0.0, 0.0], [20.0, 10.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "mood_wince".into(),
                    channel: ContactDriverChannel::ExpressionWeight,
                    source: Some("penetration_mm".into()),
                    curve: vec![[0.0, 0.0], [20.0, 0.45]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: Some([0.0, 1.0]),
                    spring_freq_hz: None,
                    damping: None,
                },
            ],
        };
        let actor_driver = ContactDriverSpec {
            id: "actor_flex".into(),
            target_role: Some("initiator".into()),
            source_socket: None,
            source_part: Some("chest".into()),
            inputs: vec!["penetration_mm".into()],
            targets: vec![ContactDriverTargetSpec {
                bone: "SKEL_R_UpperArm".into(),
                channel: ContactDriverChannel::ScaleUniform,
                source: Some("penetration_mm".into()),
                curve: vec![[0.0, 0.0], [20.0, 0.08]],
                scale_by: None,
                gain: 1.0,
                clamp: None,
                spring_freq_hz: None,
                damping: None,
            }],
        };

        let drivers = [receiver_driver, actor_driver];
        let mut rt = ContactDriverRuntime::new();

        // 1. Inactive contact -> skips emitting zero overrides completely!
        let idle = rt.evaluate_for_role(
            Some("receiver"),
            &drivers,
            &BTreeMap::new(),
            &BTreeMap::new(),
            1.0 / 60.0,
        );
        assert!(idle.bone_overrides.is_empty());
        assert!(idle.expression_weights.is_empty());

        // 2. Active contact -> receiver gets ScaleX/ScaleY/PosYMm & separate ExpressionWeight,
        //    with BonePoseOverride::weight == 1.0 (NEVER corrupted by 0.45 expression weight!)
        let mut contacts = BTreeMap::new();
        contacts.insert("chest".into(), (20.0, 0.5));

        let recv_out = rt.evaluate_for_role(
            Some("receiver"),
            &drivers,
            &BTreeMap::new(),
            &contacts,
            1.0 / 60.0,
        );
        assert_eq!(recv_out.bone_overrides.len(), 1);
        let sp3 = &recv_out.bone_overrides[0];
        assert_eq!(sp3.bone_id, resolve_bone_id("SKEL_Spine3"));
        assert!((sp3.weight - 1.0).abs() < 1e-6, "weight must stay 1.0, not 0.45");
        let sc = sp3.local_scale.expect("local_scale populated");
        assert!((sc[0] - 1.12).abs() < 1e-5);
        assert!((sc[1] - 0.85).abs() < 1e-5);
        assert!((sc[2] - 1.00).abs() < 1e-5);
        assert_eq!(recv_out.expression_weights.len(), 1);
        assert_eq!(recv_out.expression_weights[0].0, "mood_wince");
        assert!((recv_out.expression_weights[0].1 - 0.45).abs() < 1e-5);

        // 3. Initiator gets only its role-scoped ScaleUniform override (zero clobbering!)
        let init_out = rt.evaluate_for_role(
            Some("initiator"),
            &drivers,
            &BTreeMap::new(),
            &contacts,
            1.0 / 60.0,
        );
        assert_eq!(init_out.bone_overrides.len(), 1);
        assert_eq!(
            init_out.bone_overrides[0].bone_id,
            resolve_bone_id("SKEL_R_UpperArm")
        );
        let usc = init_out.bone_overrides[0].local_scale.unwrap();
        assert!((usc[0] - 1.08).abs() < 1e-5);
        assert!((usc[1] - 1.08).abs() < 1e-5);
        assert!((usc[2] - 1.08).abs() < 1e-5);
        assert!(init_out.expression_weights.is_empty());
    }

    #[test]
    fn anticipated_radial_strain_and_effective_probe_radius_channels_scale_facial_opening() {
        let driver = ContactDriverSpec {
            id: "size_responsive_mouth".into(),
            target_role: Some("target".into()),
            source_socket: Some("mouth_entry".into()),
            source_part: None,
            inputs: vec![
                "anticipated_radial_strain".into(),
                "effective_probe_radius_m".into(),
                "effective_probe_radius_mm".into(),
            ],
            targets: vec![
                ContactDriverTargetSpec {
                    bone: "FACIAL_jaw".into(),
                    channel: ContactDriverChannel::RotXDeg,
                    source: Some("anticipated_radial_strain".into()),
                    curve: vec![[0.0, 0.0], [1.0, 30.0], [1.5, 42.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: Some([0.0, 45.0]),
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "FACIAL_L_LipCorner".into(),
                    channel: ContactDriverChannel::PosXMm,
                    source: Some("effective_probe_radius_mm".into()),
                    curve: vec![[0.0, 0.0], [40.0, 12.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "FACIAL_R_LipCorner".into(),
                    channel: ContactDriverChannel::PosXMm,
                    source: Some("effective_probe_radius_m".into()),
                    curve: vec![[0.0, 0.0], [0.040, -12.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
            ],
        };

        let mut rt = ContactDriverRuntime::new();
        let jaw_id = resolve_bone_id("FACIAL_jaw");
        let l_corner_id = resolve_bone_id("FACIAL_L_LipCorner");
        let r_corner_id = resolve_bone_id("FACIAL_R_LipCorner");

        // Pre-entry approach (`entry_contact == false`, `radial_strain == 0.0`), but
        // `anticipated_radial_strain == 0.50` and `effective_probe_radius_m == 0.020` (20 mm).
        let mut corridors = BTreeMap::new();
        corridors.insert(
            "mouth_entry".into(),
            CorridorContactTelemetry {
                depth_m: -0.04,
                normalized_depth: 0.0,
                radial_offset_m: [0.0, 0.0],
                radial_strain: 0.0,
                axial_velocity_mps: 0.1,
                entry_contact: false,
                effective_probe_radius_m: 0.020,
                anticipated_radial_strain: 0.50,
                ..CorridorContactTelemetry::default()
            },
        );
        let out_small = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );
        let jaw_small = out_small
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == jaw_id)
            .expect("jaw override present during anticipatory approach");
        let jaw_small_deg = Quat::from_array(jaw_small.local_rotation.unwrap())
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!((jaw_small_deg - 15.0).abs() < 1e-3);

        let l_small = out_small
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == l_corner_id)
            .unwrap();
        let r_small = out_small
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == r_corner_id)
            .unwrap();
        // 20 mm / 40 mm * 12 mm = 6 mm = 0.006 m.
        assert!((l_small.local_translation.unwrap()[0] - 0.006).abs() < 1e-5);
        assert!((r_small.local_translation.unwrap()[0] + 0.006).abs() < 1e-5);

        // Larger prop (`effective_probe_radius_m == 0.040`, `anticipated_radial_strain == 1.25`)
        // drives proportionally wider jaw opening (36 deg) and lip stretch (12 mm).
        corridors.get_mut("mouth_entry").unwrap().effective_probe_radius_m = 0.040;
        corridors
            .get_mut("mouth_entry")
            .unwrap()
            .anticipated_radial_strain = 1.25;
        let out_large = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );
        let jaw_large = out_large
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == jaw_id)
            .unwrap();
        let jaw_large_deg = Quat::from_array(jaw_large.local_rotation.unwrap())
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!((jaw_large_deg - 36.0).abs() < 1e-3);
        let l_large = out_large
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == l_corner_id)
            .unwrap();
        assert!((l_large.local_translation.unwrap()[0] - 0.012).abs() < 1e-5);
    }

    #[test]
    fn grip_drag_sliding_impact_and_deep_bulge_channels_drive_pose_and_expression() {
        for expected in [
            "smoothed_axial_vel_mps",
            "sliding_speed_mps",
            "stroke_drag_mm",
            "follow_through_mm",
            "grip_offset_mm",
            "rub_intensity",
            "impact_impulse",
            "deep_bulge_factor",
        ] {
            assert!(
                VALID_CONTACT_DRIVER_INPUT_CHANNELS.contains(&expected),
                "missing canonical channel `{expected}` in VALID_CONTACT_DRIVER_INPUT_CHANNELS"
            );
        }

        let target = |bone: &str, channel: ContactDriverChannel, source: &str, curve: Vec<[f32; 2]>, gain: f32| {
            ContactDriverTargetSpec {
                bone: bone.into(),
                channel,
                source: Some(source.into()),
                curve,
                scale_by: None,
                gain,
                clamp: None,
                spring_freq_hz: None,
                damping: None,
            }
        };

        let driver = ContactDriverSpec {
            id: "corridor_rich_telemetry".into(),
            target_role: Some("target".into()),
            source_socket: Some("corridor_main".into()),
            source_part: None,
            inputs: vec!["grip_offset_mm".into()],
            targets: vec![
                target("SKEL_Spine0", ContactDriverChannel::PosYMm, "smoothed_axial_vel_mps", vec![], 10.0),
                target("SKEL_Spine1", ContactDriverChannel::PosXMm, "sliding_speed_mps", vec![], 20.0),
                target("FACIAL_L_LipCorner", ContactDriverChannel::PosYMm, "stroke_drag_mm", vec![], 1.0),
                target("FACIAL_R_LipCorner", ContactDriverChannel::PosYMm, "follow_through_mm", vec![], 1.0),
                target("SKEL_Pelvis", ContactDriverChannel::PosYMm, "grip_offset_mm", vec![], 1.0),
                target("fx_rub", ContactDriverChannel::ExpressionWeight, "rub_intensity", vec![], 1.0),
                target("SKEL_Spine2", ContactDriverChannel::RotXDeg, "impact_impulse", vec![[0.0, 0.0], [1.0, 12.0]], 1.0),
                target("SKEL_Neck_1", ContactDriverChannel::PosZMm, "deep_bulge_factor", vec![[0.0, 0.0], [1.0, 14.0]], 1.0),
            ],
        };

        let mut corridors = BTreeMap::new();
        corridors.insert(
            "corridor_main".into(),
            CorridorContactTelemetry {
                entry_contact: true,
                smoothed_axial_vel_mps: -0.5,
                is_sliding: true,
                stroke_drag_m: 0.008,
                follow_through_m: -0.003,
                rub_intensity: 0.65,
                impact_impulse: 0.5,
                deep_bulge_factor: 0.75,
                ..CorridorContactTelemetry::default()
            },
        );

        let mut rt = ContactDriverRuntime::new();
        let out = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );

        let find_bone = |name: &str| {
            let id = resolve_bone_id(name);
            out.bone_overrides
                .iter()
                .find(|o| o.bone_id == id)
                .unwrap_or_else(|| panic!("missing override for {name}"))
        };

        // smoothed_axial_vel_mps = -0.5 * 10mm = -5mm (-0.005m)
        assert!((find_bone("SKEL_Spine0").local_translation.unwrap()[1] + 0.005).abs() < 1e-6);
        // sliding_speed_mps (is_sliding = true) = |-0.5| * 20mm = +10mm (+0.010m)
        assert!((find_bone("SKEL_Spine1").local_translation.unwrap()[0] - 0.010).abs() < 1e-6);
        // stroke_drag_mm = +8mm, follow_through_mm = -3mm, grip_offset_mm = +5mm
        assert!((find_bone("FACIAL_L_LipCorner").local_translation.unwrap()[1] - 0.008).abs() < 1e-6);
        assert!((find_bone("FACIAL_R_LipCorner").local_translation.unwrap()[1] + 0.003).abs() < 1e-6);
        assert!((find_bone("SKEL_Pelvis").local_translation.unwrap()[1] - 0.005).abs() < 1e-6);
        // impact_impulse = 0.5 -> 6 deg around X
        let impact_deg = Quat::from_array(find_bone("SKEL_Spine2").local_rotation.unwrap())
            .angle_between(Quat::IDENTITY)
            .to_degrees();
        assert!((impact_deg - 6.0).abs() < 1e-3);
        // deep_bulge_factor = 0.75 -> 10.5mm (+0.0105m) on Z
        assert!((find_bone("SKEL_Neck_1").local_translation.unwrap()[2] - 0.0105).abs() < 1e-6);
        // rub_intensity = 0.65 expression weight
        assert_eq!(out.expression_weights.len(), 1);
        assert_eq!(out.expression_weights[0].0, "fx_rub");
        assert!((out.expression_weights[0].1 - 0.65).abs() < 1e-6);

        // When `is_sliding == false`, `sliding_speed_mps` must gate to 0.0.
        corridors.get_mut("corridor_main").unwrap().is_sliding = false;
        let out_stopped = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );
        let sp1_id = resolve_bone_id("SKEL_Spine1");
        let sp1 = out_stopped
            .bone_overrides
            .iter()
            .find(|o| o.bone_id == sp1_id)
            .unwrap();
        assert!(sp1.local_translation.unwrap()[0].abs() < 1e-6);
    }

    #[test]
    fn facial_bones_never_receive_non_unit_local_scale_even_from_legacy_scale_channels() {
        let driver = ContactDriverSpec {
            id: "legacy_facial_scale".to_string(),
            target_role: Some("target".to_string()),
            source_socket: Some("oral_cavity".to_string()),
            source_part: None,
            inputs: vec!["radial_strain".to_string()],
            targets: vec![
                ContactDriverTargetSpec {
                    bone: "@role:face.jaw".to_string(),
                    channel: ContactDriverChannel::RotXDeg,
                    source: Some("radial_strain".to_string()),
                    curve: vec![[0.0, 0.0], [1.0, 20.0]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "@role:face.jaw".to_string(),
                    channel: ContactDriverChannel::ScaleUniform,
                    source: Some("radial_strain".to_string()),
                    curve: vec![[0.0, 0.0], [1.0, 0.35]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "@role:face.cheek_l".to_string(),
                    channel: ContactDriverChannel::ScaleX,
                    source: Some("radial_strain".to_string()),
                    curve: vec![[0.0, 0.0], [1.0, 0.50]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
                ContactDriverTargetSpec {
                    bone: "SKEL_Spine1".to_string(),
                    channel: ContactDriverChannel::ScaleUniform,
                    source: Some("radial_strain".to_string()),
                    curve: vec![[0.0, 0.0], [1.0, 0.20]],
                    scale_by: None,
                    gain: 1.0,
                    clamp: None,
                    spring_freq_hz: None,
                    damping: None,
                },
            ],
        };

        let mut corridors = BTreeMap::new();
        corridors.insert(
            "oral_cavity".to_string(),
            CorridorContactTelemetry {
                radial_strain: 1.0,
                entry_contact: true,
                ..CorridorContactTelemetry::default()
            },
        );

        let mut rt = ContactDriverRuntime::new();
        let out = rt.evaluate_for_role(
            Some("target"),
            std::slice::from_ref(&driver),
            &corridors,
            &BTreeMap::new(),
            1.0 / 60.0,
        );

        let jaw_id = resolve_bone_id("@role:face.jaw");
        let cheek_id = resolve_bone_id("@role:face.cheek_l");
        let spine_id = resolve_bone_id("SKEL_Spine1");

        let jaw = out.bone_overrides.iter().find(|o| o.bone_id == jaw_id).unwrap();
        assert!(jaw.local_rotation.is_some());
        assert_eq!(jaw.local_scale, None, "@role:face.jaw must never receive scale");

        // Scale-only target on @role:face.cheek_l is suppressed completely.
        assert!(out.bone_overrides.iter().all(|o| o.bone_id != cheek_id));

        // Non-facial bone still receives its scale channel normally.
        let spine = out.bone_overrides.iter().find(|o| o.bone_id == spine_id).unwrap();
        assert_eq!(spine.local_scale, Some([1.2, 1.2, 1.2]));
    }
}
