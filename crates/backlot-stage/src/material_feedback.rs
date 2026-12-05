//! Biomechanical tension-to-shader micro-material feedback (Epic #25 / Tier 2A).
//!
//! Computes:
//! - LOD-invariant analytical tangent-plane area Jacobian (`stretch_blanch` / `compression_crease`)
//!   and Gram-Schmidt tangent re-orthonormalization directly from Tier 2 displacement partials
//!   (no mesh adjacency buffers required).
//! - CPU per-actor & per-region exertion/contact thermal flush and moisture dry-down state
//!   ([`ActorMaterialFeedbackState`]) preserving RAGE weather wetness (`env_wetness`).
//! - RAGE G-buffer PS pre-pack material modulation ([`evaluate_gbuffer_material_modulation`]).

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::{
    deform_field::{
        evaluate_total_displacement_cpu, safe_normalize_vec3, sanitize_vec3_clamped,
        DeformFieldPod, DEFORM_NORMAL_EPS_M, DEFORM_REGION_BELLY, DEFORM_REGION_HEAD_FACE,
        DEFORM_REGION_LIMB, DEFORM_REGION_PELVIS_LOWER, DEFORM_REGION_TORSO_CHEST,
    },
    micro_life::AffectState,
};

/// Exact ABI byte size of [`DeformMaterialFeedbackPod`] matching HLSL `float4 backlot_strain_heat`.
pub const DEFORM_MATERIAL_FEEDBACK_POD_BYTES: usize = 16;

const REGION_BITS: [u32; 5] = [
    DEFORM_REGION_HEAD_FACE,
    DEFORM_REGION_TORSO_CHEST,
    DEFORM_REGION_BELLY,
    DEFORM_REGION_PELVIS_LOWER,
    DEFORM_REGION_LIMB,
];

fn default_blanch_gain() -> f32 {
    0.35
}
fn default_flush_gain() -> f32 {
    0.45
}
fn default_moisture_gain() -> f32 {
    0.40
}
fn default_crease_wrinkle_gain() -> f32 {
    0.30
}
fn default_heat_rise_tau() -> f32 {
    6.0
}
fn default_heat_cool_tau() -> f32 {
    28.0
}
fn default_moisture_dry_tau() -> f32 {
    45.0
}
fn default_true() -> bool {
    true
}

/// Resolved per-actor biomechanical material feedback parameters (`[material_feedback]` in `body_profile.toml`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialFeedbackSpec {
    #[serde(default = "default_blanch_gain")]
    pub blanch_gain: f32,
    #[serde(default = "default_flush_gain")]
    pub flush_gain: f32,
    #[serde(default = "default_moisture_gain")]
    pub moisture_gain: f32,
    #[serde(default = "default_crease_wrinkle_gain")]
    pub crease_wrinkle_gain: f32,
    #[serde(default = "default_heat_rise_tau")]
    pub heat_rise_tau_sec: f32,
    #[serde(default = "default_heat_cool_tau")]
    pub heat_cool_tau_sec: f32,
    #[serde(default = "default_moisture_dry_tau")]
    pub moisture_dry_tau_sec: f32,
    #[serde(default = "default_true")]
    pub preserve_weather_wetness: bool,
}

impl Default for MaterialFeedbackSpec {
    fn default() -> Self {
        Self {
            blanch_gain: default_blanch_gain(),
            flush_gain: default_flush_gain(),
            moisture_gain: default_moisture_gain(),
            crease_wrinkle_gain: default_crease_wrinkle_gain(),
            heat_rise_tau_sec: default_heat_rise_tau(),
            heat_cool_tau_sec: default_heat_cool_tau(),
            moisture_dry_tau_sec: default_moisture_dry_tau(),
            preserve_weather_wetness: true,
        }
    }
}

impl MaterialFeedbackSpec {
    /// Clamp every field to safe physical bounds.
    pub fn sanitized(mut self) -> Self {
        self.blanch_gain = sanitize_range(self.blanch_gain, 0.0, 1.5, default_blanch_gain());
        self.flush_gain = sanitize_range(self.flush_gain, 0.0, 1.5, default_flush_gain());
        self.moisture_gain = sanitize_range(self.moisture_gain, 0.0, 1.5, default_moisture_gain());
        self.crease_wrinkle_gain = sanitize_range(
            self.crease_wrinkle_gain,
            0.0,
            1.5,
            default_crease_wrinkle_gain(),
        );
        self.heat_rise_tau_sec =
            sanitize_range(self.heat_rise_tau_sec, 0.5, 60.0, default_heat_rise_tau());
        self.heat_cool_tau_sec =
            sanitize_range(self.heat_cool_tau_sec, 1.0, 180.0, default_heat_cool_tau());
        self.moisture_dry_tau_sec =
            sanitize_range(self.moisture_dry_tau_sec, 1.0, 300.0, default_moisture_dry_tau());
        self
    }

    /// Apply a partial mod/user overlay cleanly without disturbing unspecified fields.
    pub fn apply_overlay(&mut self, overlay: &MaterialFeedbackOverlaySpec) {
        if let Some(v) = overlay.blanch_gain {
            self.blanch_gain = v;
        }
        if let Some(v) = overlay.flush_gain {
            self.flush_gain = v;
        }
        if let Some(v) = overlay.moisture_gain {
            self.moisture_gain = v;
        }
        if let Some(v) = overlay.crease_wrinkle_gain {
            self.crease_wrinkle_gain = v;
        }
        if let Some(v) = overlay.heat_rise_tau_sec {
            self.heat_rise_tau_sec = v;
        }
        if let Some(v) = overlay.heat_cool_tau_sec {
            self.heat_cool_tau_sec = v;
        }
        if let Some(v) = overlay.moisture_dry_tau_sec {
            self.moisture_dry_tau_sec = v;
        }
        if let Some(v) = overlay.preserve_weather_wetness {
            self.preserve_weather_wetness = v;
        }
        *self = self.sanitized();
    }
}

/// Optional field-level `[material_feedback]` overlay authored in `body_profile.toml` so
/// independent mods compose without clobbering unrelated body metrics or sockets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialFeedbackOverlaySpec {
    pub blanch_gain: Option<f32>,
    pub flush_gain: Option<f32>,
    pub moisture_gain: Option<f32>,
    pub crease_wrinkle_gain: Option<f32>,
    pub heat_rise_tau_sec: Option<f32>,
    pub heat_cool_tau_sec: Option<f32>,
    pub moisture_dry_tau_sec: Option<f32>,
    pub preserve_weather_wetness: Option<bool>,
}

/// 16-byte GPU-ready strain & thermal interpolant matching HLSL `float4 backlot_strain_heat`.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct DeformMaterialFeedbackPod {
    pub stretch_blanch: f32,
    pub compression_crease: f32,
    pub heat_flush: f32,
    pub moisture_sheen: f32,
}

const _: () = {
    assert!(core::mem::size_of::<DeformMaterialFeedbackPod>() == DEFORM_MATERIAL_FEEDBACK_POD_BYTES);
    assert!(core::mem::align_of::<DeformMaterialFeedbackPod>() == 16);
    assert!(core::mem::offset_of!(DeformMaterialFeedbackPod, stretch_blanch) == 0);
    assert!(core::mem::offset_of!(DeformMaterialFeedbackPod, compression_crease) == 4);
    assert!(core::mem::offset_of!(DeformMaterialFeedbackPod, heat_flush) == 8);
    assert!(core::mem::offset_of!(DeformMaterialFeedbackPod, moisture_sheen) == 12);
};

/// RAGE G-buffer PS pre-pack material modulation outputs (`RT0..RT3`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct GBufferMaterialPatch {
    pub roughness: f32,
    pub sss_weight: f32,
    pub sss_tint_shift: [f32; 3],
    pub wrinkle_weight: f32,
    pub effective_wetness: f32,
}

/// Evaluate RAGE G-buffer pre-pack material modulation from `strain_heat` while preserving
/// existing environmental rain/mud wetness (`env_wetness`).
pub fn evaluate_gbuffer_material_modulation(
    strain_heat: DeformMaterialFeedbackPod,
    base_roughness: f32,
    base_sss_weight: f32,
    env_wetness: f32,
    spec: &MaterialFeedbackSpec,
) -> GBufferMaterialPatch {
    let s = spec.sanitized();
    let stretch = sanitize_unit(strain_heat.stretch_blanch);
    let comp = sanitize_unit(strain_heat.compression_crease);
    let heat = sanitize_unit(strain_heat.heat_flush);
    let moist = sanitize_unit(strain_heat.moisture_sheen);
    let env_w = sanitize_unit(env_wetness);
    let base_r = sanitize_range(base_roughness, 0.05, 1.0, 0.55);
    let base_sss = sanitize_range(base_sss_weight, 0.0, 1.0, 0.45);

    let effective_wetness = if s.preserve_weather_wetness {
        env_w.max(moist)
    } else {
        moist
    };

    let sheen_drop = (effective_wetness * 0.35 * (s.moisture_gain / 0.40).clamp(0.0, 2.0)).clamp(0.0, 0.45);
    let roughness = (base_r * (1.0 - sheen_drop)).clamp(0.12, 1.0);

    let blanch = (stretch * s.blanch_gain).clamp(0.0, 1.0);
    let flush = (heat * s.flush_gain).clamp(0.0, 1.0);
    let sss_weight = (base_sss + 0.28 * flush - 0.14 * blanch).clamp(0.0, 1.0);

    // Warm vascular pink/red shift on flush, subtle pale desaturation on high tension blanch.
    let sss_tint_shift = [
        (0.22 * flush + 0.08 * blanch).clamp(-0.5, 0.5),
        (-0.12 * flush + 0.06 * blanch).clamp(-0.5, 0.5),
        (-0.14 * flush + 0.04 * blanch).clamp(-0.5, 0.5),
    ];

    let wrinkle_weight = (comp * s.crease_wrinkle_gain).clamp(0.0, 1.0);

    GBufferMaterialPatch {
        roughness,
        sss_weight,
        sss_tint_shift,
        wrinkle_weight,
        effective_wetness,
    }
}

/// Compute analytical tangent-plane area strain `(stretch_strain, compression_strain)` and
/// Gram-Schmidt orthonormalized tangent vector from displacement partials `(e1, e2)`.
///
/// Mirrors the HLSL kernel in `backlot_tier2_material_feedback.hlsl` with zero mesh adjacency.
#[allow(clippy::too_many_arguments)]
pub fn compute_jacobian_strain_and_tangent(
    t1: Vec3,
    t2: Vec3,
    unit_n: Vec3,
    out_normal: Vec3,
    e1: Vec3,
    e2: Vec3,
    eps_m: f32,
    tangent: Vec3,
) -> (Vec3, f32, f32) {
    let safe_eps = if eps_m.is_finite() && eps_m > 1e-6 {
        eps_m
    } else {
        DEFORM_NORMAL_EPS_M
    };
    let safe_out_n = safe_normalize_vec3(out_normal, Vec3::Z);
    let area_ratio = if e1.is_finite() && e2.is_finite() {
        e1.cross(e2).length() / (safe_eps * safe_eps)
    } else {
        1.0
    };
    let safe_ratio = if area_ratio.is_finite() {
        area_ratio.clamp(0.2, 3.0)
    } else {
        1.0
    };
    // Amplify modest geometric area stretch/compression so elastic skin strain registers cleanly.
    let stretch_strain = ((safe_ratio - 1.0) * 1.8).clamp(0.0, 1.0);
    let compression_strain = ((1.0 - safe_ratio) * 1.8).clamp(0.0, 1.0);

    let safe_tan = safe_normalize_vec3(tangent, t1);
    let u_t = safe_tan.dot(t1);
    let v_t = safe_tan.dot(t2);
    let w_n = safe_tan.dot(unit_n);
    let pushed = (e1 * u_t + e2 * v_t) / safe_eps + safe_out_n * w_n;
    let ortho = pushed - safe_out_n * pushed.dot(safe_out_n);
    let fallback_t = safe_normalize_vec3(t1 - safe_out_n * t1.dot(safe_out_n), Vec3::X);
    let out_tangent = safe_normalize_vec3(ortho, fallback_t);

    (out_tangent, stretch_strain, compression_strain)
}

/// Summary snapshot emitted per actor each scene tick from [`ActorMaterialFeedbackState::step`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ActorMaterialFeedbackSample {
    pub regional_heat: [f32; 5],
    pub regional_moisture: [f32; 5],
    pub global_exertion_flush: f32,
    pub global_moisture_sheen: f32,
    pub peak_heat: f32,
    pub peak_moisture: f32,
}

/// CPU-side LOD-invariant exertion heat & moisture dry-down integrator per actor (zero allocations).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct ActorMaterialFeedbackState {
    pub regional_heat: [f32; 5],
    pub regional_moisture: [f32; 5],
    pub global_exertion_flush: f32,
    pub global_moisture_sheen: f32,
}

impl ActorMaterialFeedbackState {
    /// Advance regional heat & moisture accumulators asymmetrically over `dt` seconds.
    pub fn step(
        &mut self,
        affect: &AffectState,
        contact_friction_power: f32,
        active_region_mask: u32,
        env_wetness: f32,
        spec: &MaterialFeedbackSpec,
        dt: f32,
    ) -> ActorMaterialFeedbackSample {
        let s = spec.sanitized();
        let safe_dt = if dt.is_finite() && dt > 0.0 {
            dt.min(0.25)
        } else {
            0.0
        };
        let friction = sanitize_range(contact_friction_power, 0.0, 2.0, 0.0);
        let env_w = sanitize_unit(env_wetness);
        let exertion = sanitize_unit(affect.exertion);
        let arousal = sanitize_unit(affect.arousal);
        let tension = sanitize_unit(affect.tension);

        let global_heat_target =
            ((0.50 * exertion + 0.35 * arousal + 0.15 * tension) * s.flush_gain).clamp(0.0, 1.0);
        let global_moist_target =
            ((0.55 * exertion + 0.45 * arousal) * s.moisture_gain).clamp(0.0, 1.0);

        self.global_exertion_flush = step_asym_exp(
            sanitize_unit(self.global_exertion_flush),
            global_heat_target,
            s.heat_rise_tau_sec,
            s.heat_cool_tau_sec,
            safe_dt,
        );
        self.global_moisture_sheen = step_asym_exp(
            sanitize_unit(self.global_moisture_sheen),
            global_moist_target,
            s.heat_rise_tau_sec * 1.4,
            s.moisture_dry_tau_sec,
            safe_dt,
        );

        let mut peak_heat = self.global_exertion_flush;
        let mut peak_moisture = if s.preserve_weather_wetness {
            self.global_moisture_sheen.max(env_w)
        } else {
            self.global_moisture_sheen
        };

        for (i, &bit) in REGION_BITS.iter().enumerate() {
            let touched = (active_region_mask & bit) != 0;
            let contact_boost = if touched { friction.clamp(0.0, 1.0) } else { 0.0 };
            let target_heat = (global_heat_target * 0.65 + 0.55 * contact_boost * s.flush_gain)
                .clamp(0.0, 1.0);
            let target_moist = (global_moist_target * 0.70 + 0.45 * contact_boost * s.moisture_gain)
                .clamp(0.0, 1.0);

            self.regional_heat[i] = step_asym_exp(
                sanitize_unit(self.regional_heat[i]),
                target_heat,
                s.heat_rise_tau_sec,
                s.heat_cool_tau_sec,
                safe_dt,
            );
            self.regional_moisture[i] = step_asym_exp(
                sanitize_unit(self.regional_moisture[i]),
                target_moist,
                s.heat_rise_tau_sec * 1.4,
                s.moisture_dry_tau_sec,
                safe_dt,
            );
            peak_heat = peak_heat.max(self.regional_heat[i]);
            peak_moisture = peak_moisture.max(self.regional_moisture[i]);
        }

        ActorMaterialFeedbackSample {
            regional_heat: self.regional_heat,
            regional_moisture: self.regional_moisture,
            global_exertion_flush: self.global_exertion_flush,
            global_moisture_sheen: self.global_moisture_sheen,
            peak_heat: peak_heat.clamp(0.0, 1.0),
            peak_moisture: peak_moisture.clamp(0.0, 1.0),
        }
    }

    /// Query accumulated `(heat_flush, moisture_sheen)` for the given `region_mask`.
    pub fn region_heat_and_moisture(&self, region_mask: u32) -> (f32, f32) {
        let mut heat = self.global_exertion_flush;
        let mut moist = self.global_moisture_sheen;
        for (i, &bit) in REGION_BITS.iter().enumerate() {
            if (region_mask & bit) != 0 {
                heat = heat.max(self.regional_heat[i]);
                moist = moist.max(self.regional_moisture[i]);
            }
        }
        (sanitize_unit(heat), sanitize_unit(moist))
    }
}

/// Complete vertex deformation + strain/heat + G-buffer feedback evaluation result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeformVertexFeedbackResult {
    pub pos: Vec3,
    pub normal: Vec3,
    pub tangent: Vec3,
    pub feedback: DeformMaterialFeedbackPod,
    pub gbuffer: GBufferMaterialPatch,
}

/// Evaluate Tier 2 deformation, analytical Jacobian strain, Gram-Schmidt tangent, CPU heat/moisture,
/// and RAGE G-buffer modulation for one skinned vertex (parity reference for HLSL compute shader).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_deform_vertex_with_feedback_cpu(
    pos: Vec3,
    normal: Vec3,
    tangent: Vec3,
    vertex_region_mask: u32,
    primitives: &[DeformFieldPod],
    actor_slot_filter: Option<u32>,
    thermal_state: &ActorMaterialFeedbackState,
    spec: &MaterialFeedbackSpec,
    base_roughness: f32,
    base_sss_weight: f32,
    env_wetness: f32,
) -> DeformVertexFeedbackResult {
    let safe_pos = sanitize_vec3_clamped(pos, Vec3::ZERO, 1_000_000.0);
    let unit_n = safe_normalize_vec3(normal, Vec3::Z);
    let (heat_flush, moisture_sheen) = thermal_state.region_heat_and_moisture(vertex_region_mask);

    let up_hint = if unit_n.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let t1 = safe_normalize_vec3(up_hint.cross(unit_n), Vec3::X);
    let t2 = unit_n.cross(t1);
    let safe_tan = safe_normalize_vec3(tangent - unit_n * tangent.dot(unit_n), t1);

    if primitives.is_empty() {
        let feedback = DeformMaterialFeedbackPod {
            stretch_blanch: 0.0,
            compression_crease: 0.0,
            heat_flush,
            moisture_sheen,
        };
        let gbuffer = evaluate_gbuffer_material_modulation(
            feedback,
            base_roughness,
            base_sss_weight,
            env_wetness,
            spec,
        );
        return DeformVertexFeedbackResult {
            pos: safe_pos,
            normal: unit_n,
            tangent: safe_tan,
            feedback,
            gbuffer,
        };
    }

    let (d0, touched) = evaluate_total_displacement_cpu(
        safe_pos,
        unit_n,
        primitives,
        actor_slot_filter,
        vertex_region_mask,
        DEFORM_NORMAL_EPS_M * 2.0,
    );

    if !touched {
        let feedback = DeformMaterialFeedbackPod {
            stretch_blanch: 0.0,
            compression_crease: 0.0,
            heat_flush,
            moisture_sheen,
        };
        let gbuffer = evaluate_gbuffer_material_modulation(
            feedback,
            base_roughness,
            base_sss_weight,
            env_wetness,
            spec,
        );
        return DeformVertexFeedbackResult {
            pos: safe_pos,
            normal: unit_n,
            tangent: safe_tan,
            feedback,
            gbuffer,
        };
    }

    let out_pos = safe_pos + d0;
    let (d1, _) = evaluate_total_displacement_cpu(
        safe_pos + t1 * DEFORM_NORMAL_EPS_M,
        unit_n,
        primitives,
        actor_slot_filter,
        vertex_region_mask,
        0.0,
    );
    let (d2, _) = evaluate_total_displacement_cpu(
        safe_pos + t2 * DEFORM_NORMAL_EPS_M,
        unit_n,
        primitives,
        actor_slot_filter,
        vertex_region_mask,
        0.0,
    );

    let e1 = t1 * DEFORM_NORMAL_EPS_M + (d1 - d0);
    let e2 = t2 * DEFORM_NORMAL_EPS_M + (d2 - d0);
    let raw_n = e1.cross(e2);
    let raw_n_sq = raw_n.length_squared();
    let out_normal = if raw_n.is_finite() && raw_n_sq > 1e-14 && raw_n.dot(unit_n) > 0.0 {
        raw_n / raw_n_sq.sqrt()
    } else {
        unit_n
    };

    let (out_tangent, stretch_blanch, compression_crease) = compute_jacobian_strain_and_tangent(
        t1,
        t2,
        unit_n,
        out_normal,
        e1,
        e2,
        DEFORM_NORMAL_EPS_M,
        safe_tan,
    );

    let feedback = DeformMaterialFeedbackPod {
        stretch_blanch,
        compression_crease,
        heat_flush,
        moisture_sheen,
    };
    let gbuffer = evaluate_gbuffer_material_modulation(
        feedback,
        base_roughness,
        base_sss_weight,
        env_wetness,
        spec,
    );

    DeformVertexFeedbackResult {
        pos: out_pos,
        normal: out_normal,
        tangent: out_tangent,
        feedback,
        gbuffer,
    }
}

#[inline]
fn sanitize_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

#[inline]
fn sanitize_range(v: f32, lo: f32, hi: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(lo, hi)
    } else {
        fallback
    }
}

#[inline]
fn step_asym_exp(cur: f32, target: f32, tau_up: f32, tau_down: f32, dt: f32) -> f32 {
    if dt <= 0.0 {
        return cur.clamp(0.0, 1.0);
    }
    let tau = if target > cur { tau_up } else { tau_down }.max(0.05);
    let k = 1.0 - (-dt / tau).exp();
    (cur + (target - cur) * k).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deform_field::{DeformPrimitiveKind, DEFORM_FLAG_VOLUME_PRESERVE, DEFORM_REGION_ALL};

    #[test]
    fn jacobian_strain_detects_radial_stretch_and_compression_with_orthonormal_tangent() {
        let thermal = ActorMaterialFeedbackState::default();
        let spec = MaterialFeedbackSpec::default();

        // 1) RadialStretch: vertex on the inner dilated lip (`r = 0.012 < inner_r = 0.015`) stretches
        //    purely circumferentially => area_ratio > 1.0 => stretch_blanch > 0.
        let stretch_prim = [DeformFieldPod::new(
            DeformPrimitiveKind::RadialStretch,
            [0.0, 0.0, 0.0],
            0.12,
            [0.0, 1.0, 0.0],
            0.030,
            [0.015, 0.0, 0.0],
            2.0,
            0,
            DEFORM_REGION_PELVIS_LOWER,
            0,
        )];
        let res_stretch = evaluate_deform_vertex_with_feedback_cpu(
            Vec3::new(0.012, 0.0, 0.0),
            Vec3::Y,
            Vec3::X,
            DEFORM_REGION_PELVIS_LOWER,
            &stretch_prim,
            Some(0),
            &thermal,
            &spec,
            0.55,
            0.45,
            0.0,
        );
        assert!(
            res_stretch.feedback.stretch_blanch > 0.05,
            "RadialStretch inner plateau should trigger positive stretch_blanch, got {}",
            res_stretch.feedback.stretch_blanch
        );
        assert!((res_stretch.tangent.length() - 1.0).abs() < 1e-5);
        assert!(res_stretch.tangent.dot(res_stretch.normal).abs() < 1e-5);

        // Decaying collar (`r = 0.045`) exhibits positive radial compression strain (`compression_crease > 0`).
        let res_collar = evaluate_deform_vertex_with_feedback_cpu(
            Vec3::new(0.045, 0.0, 0.0),
            Vec3::Y,
            Vec3::X,
            DEFORM_REGION_PELVIS_LOWER,
            &stretch_prim,
            Some(0),
            &thermal,
            &spec,
            0.55,
            0.45,
            0.0,
        );
        assert!(
            res_collar.feedback.compression_crease > 0.05,
            "RadialStretch outer collar should exhibit compression crease, got {}",
            res_collar.feedback.compression_crease
        );

        // 2) Negative-volume SquashVolume compression along normal compresses local tangent area
        //    on the wall perimeter where tangent vectors deflect inward -> orthonormal tangent preserved.
        let indent_prim = [DeformFieldPod::new(
            DeformPrimitiveKind::Indent,
            [0.0, 0.0, 0.0],
            0.08,
            [0.0, 0.0, -1.0],
            0.032,
            [0.0; 3],
            2.0,
            0,
            DEFORM_REGION_TORSO_CHEST,
            DEFORM_FLAG_VOLUME_PRESERVE,
        )];
        let res_indent = evaluate_deform_vertex_with_feedback_cpu(
            Vec3::new(0.025, 0.0, 0.0),
            Vec3::Z,
            Vec3::X,
            DEFORM_REGION_TORSO_CHEST,
            &indent_prim,
            Some(0),
            &thermal,
            &spec,
            0.55,
            0.45,
            0.0,
        );
        assert!((res_indent.tangent.length() - 1.0).abs() < 1e-5);
        assert!(
            res_indent.tangent.dot(res_indent.normal).abs() < 1e-5,
            "Gram-Schmidt tangent must remain orthogonal to perturbed normal"
        );
        assert!(res_indent.normal.z > 0.5 && (res_indent.normal - Vec3::Z).length() > 0.05);
    }

    #[test]
    fn cpu_thermal_and_moisture_state_rises_cools_and_preserves_weather_wetness() {
        let spec = MaterialFeedbackSpec::default();
        let mut st = ActorMaterialFeedbackState::default();
        let high_affect = AffectState {
            exertion: 0.9,
            arousal: 0.85,
            tension: 0.4,
            valence: 0.2,
            fatigue: 0.3,
        };

        // Rise over 10 seconds with active pelvic friction (tau_up = 6s => 1 - exp(-10/6) ~ 81%).
        let mut prev_heat = 0.0;
        for _ in 0..600 {
            let s = st.step(
                &high_affect,
                1.2,
                DEFORM_REGION_PELVIS_LOWER,
                0.0,
                &spec,
                1.0 / 60.0,
            );
            assert!(s.peak_heat >= prev_heat - 1e-6);
            prev_heat = s.peak_heat;
        }
        assert!(prev_heat > 0.35, "expected flush rise under exertion, got {prev_heat}");

        // Cool & dry down at rest.
        let calm = AffectState::default();
        let after_cool = st.step(&calm, 0.0, 0, 0.0, &spec, 0.25);
        let cool_2 = (0..600)
            .map(|_| st.step(&calm, 0.0, 0, 0.0, &spec, 1.0 / 60.0))
            .last()
            .unwrap();
        assert!(cool_2.peak_heat < after_cool.peak_heat);
        assert!(cool_2.peak_moisture < after_cool.peak_moisture);

        // Weather wetness preservation: rain wetness `0.75` cannot be wiped out by lower dry sweat.
        let (h, m) = st.region_heat_and_moisture(DEFORM_REGION_PELVIS_LOWER);
        let pod = DeformMaterialFeedbackPod {
            stretch_blanch: 0.0,
            compression_crease: 0.2,
            heat_flush: h,
            moisture_sheen: m,
        };
        let patch = evaluate_gbuffer_material_modulation(pod, 0.58, 0.45, 0.75, &spec);
        assert!(
            patch.effective_wetness >= 0.75,
            "weather wetness 0.75 must be preserved: got {}",
            patch.effective_wetness
        );
        assert!(patch.roughness >= 0.12 && patch.roughness < 0.58);

        // NaN resilience check.
        let mut nan_st = ActorMaterialFeedbackState::default();
        let bad_affect = AffectState {
            exertion: f32::NAN,
            arousal: f32::INFINITY,
            tension: f32::NEG_INFINITY,
            valence: 0.0,
            fatigue: f32::NAN,
        };
        let res = nan_st.step(&bad_affect, f32::NAN, DEFORM_REGION_ALL, f32::NAN, &spec, f32::NAN);
        assert!(res.peak_heat.is_finite() && res.peak_moisture.is_finite());
    }
}
