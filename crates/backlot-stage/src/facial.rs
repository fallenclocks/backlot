//! Engine-agnostic anatomical facial synergy solver (`@role:face.*`).
//!
//! Computes physically grounded per-bone pose overrides across the full anatomical facial rig
//! (jaw hinge, orbicularis-oris lip ring, bilateral cheek/masseter pouches, and 4-bone tongue
//! chain) using exclusively semantic `@role:face.*` tokens.
//!
//! **Hard Unity Scale Invariant:** Every emitted [`BonePoseOverride`] on `@role:face.*` has
//! `local_scale: None` (`scale_uniform == 1.0`), eliminating scale-induced facial mesh distortion.

use backlot_bridge::{resolve_bone_id, BonePoseOverride};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::corridor::CorridorContactTelemetry;

/// Maximum anatomical jaw hinge rotation around local `+X` in degrees.
pub const MAX_JAW_ROT_X_DEG: f32 = 22.0;

/// Maximum axial lip skin drag displacement in millimeters (`<= 10 mm`).
pub const MAX_LIP_AXIAL_DRAG_MM: f32 = 10.0;

/// Maximum radial cheek/masseter pushout per bone in millimeters (`<= 6 mm`).
pub const MAX_CHEEK_PUSHOUT_MM: f32 = 6.0;

/// Canonical `@role:face.*` tokens driven by [`AnatomicalFacialSolver`].
pub const ROLE_FACE_JAW: &str = "@role:face.jaw";
pub const ROLE_FACE_LIP_UPPER: &str = "@role:face.lip_upper";
pub const ROLE_FACE_LIP_UPPER_L: &str = "@role:face.lip_upper_l";
pub const ROLE_FACE_LIP_UPPER_R: &str = "@role:face.lip_upper_r";
pub const ROLE_FACE_LIP_LOWER: &str = "@role:face.lip_lower";
pub const ROLE_FACE_LIP_LOWER_L: &str = "@role:face.lip_lower_l";
pub const ROLE_FACE_LIP_LOWER_R: &str = "@role:face.lip_lower_r";
pub const ROLE_FACE_LIP_CORNER_L: &str = "@role:face.lip_corner_l";
pub const ROLE_FACE_LIP_CORNER_R: &str = "@role:face.lip_corner_r";
pub const ROLE_FACE_CHEEK_LOWER_L: &str = "@role:face.cheek_lower_l";
pub const ROLE_FACE_CHEEK_LOWER_R: &str = "@role:face.cheek_lower_r";
pub const ROLE_FACE_CHEEK_INNER_L: &str = "@role:face.cheek_inner_l";
pub const ROLE_FACE_CHEEK_INNER_R: &str = "@role:face.cheek_inner_r";
pub const ROLE_FACE_CHEEK_OUTER_L: &str = "@role:face.cheek_outer_l";
pub const ROLE_FACE_CHEEK_OUTER_R: &str = "@role:face.cheek_outer_r";
pub const ROLE_FACE_MASSETER_L: &str = "@role:face.masseter_l";
pub const ROLE_FACE_MASSETER_R: &str = "@role:face.masseter_r";
pub const ROLE_FACE_TONGUE: &str = "@role:face.tongue";
pub const ROLE_FACE_TONGUE_2: &str = "@role:face.tongue_2";
pub const ROLE_FACE_TONGUE_3: &str = "@role:face.tongue_3";
pub const ROLE_FACE_TONGUE_4: &str = "@role:face.tongue_4";

/// Returns `true` if `bone_name` targets a facial role or facial rig bone (`@role:face.*`,
/// `FACIAL_*`, `FB_*`, `FACE_*`) that must strictly obey the unity-scale invariant
/// (`local_scale: None`).
#[inline]
pub fn is_facial_bone_name(bone_name: &str) -> bool {
    let trimmed = bone_name.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.len() >= 11 && trimmed[..11].eq_ignore_ascii_case("@role:face.") {
        return true;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.starts_with("FB_") || upper.starts_with("FACIAL_") || upper.starts_with("FACE_")
}

/// Tuning parameters for [`AnatomicalFacialSolver`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnatomicalFacialConfig {
    /// Maximum rigid jaw hinge angle around local `+X` in degrees (clamped to `[0°, 38°]`).
    pub max_jaw_rot_x_deg: f32,
    /// Resting oral clearance radius in meters before jaw opening engages.
    pub jaw_rest_clearance_m: f32,
    /// Probe radius in meters corresponding to full jaw opening demand.
    pub jaw_full_open_radius_m: f32,
    /// Maximum orbicularis-oris vertical lip parting in millimeters.
    pub max_lip_parting_mm: f32,
    /// Maximum bilateral lip corner widening in millimeters.
    pub max_lip_corner_widen_mm: f32,
    /// Maximum axial lip skin drag displacement in millimeters (hard-clamped to `<= 10 mm`).
    pub max_lip_drag_mm: f32,
    /// Maximum radial cheek/masseter pushout per bone in millimeters (hard-clamped to `<= 6 mm`).
    pub max_cheek_pushout_mm: f32,
    /// Maximum tongue tip retraction in millimeters.
    pub max_tongue_retract_mm: f32,
    /// Framerate-independent exponential smoothing time constant in seconds.
    pub smoothing_tau_sec: f32,
}

impl Default for AnatomicalFacialConfig {
    fn default() -> Self {
        Self {
            max_jaw_rot_x_deg: 20.0,
            jaw_rest_clearance_m: 0.002,
            jaw_full_open_radius_m: 0.032,
            max_lip_parting_mm: 11.0,
            max_lip_corner_widen_mm: 8.5,
            max_lip_drag_mm: MAX_LIP_AXIAL_DRAG_MM,
            max_cheek_pushout_mm: MAX_CHEEK_PUSHOUT_MM,
            max_tongue_retract_mm: 11.0,
            smoothing_tau_sec: 0.040,
        }
    }
}

impl AnatomicalFacialConfig {
    /// Return a sanitized copy with all safety clamps enforced.
    pub fn sanitized(self) -> Self {
        let def = Self::default();
        let fin = |v: f32, fb: f32| if v.is_finite() { v } else { fb };
        let rest_r = fin(self.jaw_rest_clearance_m, def.jaw_rest_clearance_m).clamp(0.0, 0.025);
        let full_r = fin(self.jaw_full_open_radius_m, def.jaw_full_open_radius_m)
            .clamp(rest_r + 0.005, 0.080);
        Self {
            max_jaw_rot_x_deg: fin(self.max_jaw_rot_x_deg, def.max_jaw_rot_x_deg)
                .clamp(0.0, MAX_JAW_ROT_X_DEG),
            jaw_rest_clearance_m: rest_r,
            jaw_full_open_radius_m: full_r,
            max_lip_parting_mm: fin(self.max_lip_parting_mm, def.max_lip_parting_mm)
                .clamp(0.0, 20.0),
            max_lip_corner_widen_mm: fin(self.max_lip_corner_widen_mm, def.max_lip_corner_widen_mm)
                .clamp(0.0, 16.0),
            max_lip_drag_mm: fin(self.max_lip_drag_mm, def.max_lip_drag_mm)
                .clamp(0.0, MAX_LIP_AXIAL_DRAG_MM),
            max_cheek_pushout_mm: fin(self.max_cheek_pushout_mm, def.max_cheek_pushout_mm)
                .clamp(0.0, MAX_CHEEK_PUSHOUT_MM),
            max_tongue_retract_mm: fin(self.max_tongue_retract_mm, def.max_tongue_retract_mm)
                .clamp(0.0, 18.0),
            smoothing_tau_sec: fin(self.smoothing_tau_sec, def.smoothing_tau_sec).clamp(0.0, 0.5),
        }
    }
}

/// Frame-level oral corridor/contact inputs consumed by [`AnatomicalFacialSolver`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AnatomicalFacialInput {
    /// Cross-sectional radius of the incoming probe at the oral entry plane (meters).
    pub effective_probe_radius_m: f32,
    /// Anticipatory radial strain ramping across the pre-entry funnel before lip touch.
    pub anticipated_radial_strain: f32,
    /// Active radial strain at the oral entry ring during contact.
    pub radial_strain: f32,
    /// Normalized insertion depth (`0.0..=1.0`).
    pub normalized_depth: f32,
    /// Whether the probe is actively contacting the oral entry plane.
    pub entry_contact: bool,
    /// Lateral (`[0]`, `+X` = left, `-X` = right) and vertical (`[1]`, `+Z` = up) offset in meters.
    pub radial_offset_m: [f32; 2],
    /// Signed axial skin drag displacement from LuGre friction (meters).
    pub stroke_drag_m: f32,
    /// Signed inertial follow-through displacement at stroke reversals (meters).
    pub follow_through_m: f32,
    /// Deep-corridor wall bulge driver (`0.0..=1.5`).
    pub deep_bulge_factor: f32,
    /// Pre-entry approach weight (`0.0..=1.0`).
    pub approach_weight: f32,
}

impl AnatomicalFacialInput {
    /// Construct an [`AnatomicalFacialInput`] directly from live [`CorridorContactTelemetry`].
    pub fn from_corridor_telemetry(tel: &CorridorContactTelemetry, approach_weight: f32) -> Self {
        Self {
            effective_probe_radius_m: tel.effective_probe_radius_m,
            anticipated_radial_strain: tel.anticipated_radial_strain,
            radial_strain: tel.radial_strain,
            normalized_depth: tel.normalized_depth,
            entry_contact: tel.entry_contact,
            radial_offset_m: tel.radial_offset_m,
            stroke_drag_m: tel.stroke_drag_m,
            follow_through_m: tel.follow_through_m,
            deep_bulge_factor: tel.deep_bulge_factor,
            approach_weight,
        }
    }
}

/// Solved facial pose overrides and diagnostic scalars emitted by [`AnatomicalFacialSolver`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnatomicalFacialOutput {
    /// Emitted `@role:face.*` pose overrides (every override strictly has `local_scale: None`).
    pub overrides: Vec<BonePoseOverride>,
    /// Rigid `@role:face.jaw` local `+X` rotation in degrees (`[0°, 38°]`).
    pub jaw_rot_x_deg: f32,
    /// Peak orbicularis-oris vertical lip parting in millimeters.
    pub lip_parting_mm: f32,
    /// Bilateral lip corner lateral widening in millimeters.
    pub lip_corner_widen_mm: f32,
    /// Clamped axial lip skin drag in millimeters (`[-10 mm, +10 mm]`).
    pub lip_axial_drag_mm: f32,
    /// Peak left cheek radial pushout in millimeters (`[0 mm, 6 mm]`).
    pub cheek_pushout_l_mm: f32,
    /// Peak right cheek radial pushout in millimeters (`[0 mm, 6 mm]`).
    pub cheek_pushout_r_mm: f32,
    /// Peak tongue tip retraction in millimeters.
    pub tongue_retract_mm: f32,
}

/// Stateful, framerate-independent anatomical facial synergy solver.
///
/// Drives:
/// 1. Rigid `@role:face.jaw` hinge rotation (`[0°, 38°]`).
/// 2. Cosine-weighted orbicularis-oris lip ring (`lip_upper[_l/_r]`, `lip_lower[_l/_r]`,
///    `lip_corner_{l,r}`) with axial skin drag clamped to `<= 10 mm`.
/// 3. Smooth bilateral/asymmetric cheek pushout (`cheek_lower_{l,r}`, `cheek_inner_{l,r}`,
///    `cheek_outer_{l,r}`, `masseter_{l,r}`) clamped to `<= 6 mm` per bone.
/// 4. Subtle graded tongue retraction (`tongue`..`tongue_4`).
#[derive(Debug, Clone, PartialEq)]
pub struct AnatomicalFacialSolver {
    config: AnatomicalFacialConfig,
    jaw_deg: f32,
    lip_parting_mm: f32,
    lip_widen_mm: f32,
    lip_drag_mm: f32,
    cheek_l_mm: f32,
    cheek_r_mm: f32,
    tongue_mm: f32,
}

impl Default for AnatomicalFacialSolver {
    fn default() -> Self {
        Self::new(AnatomicalFacialConfig::default())
    }
}

impl AnatomicalFacialSolver {
    /// Create a new [`AnatomicalFacialSolver`] with sanitized `config`.
    pub fn new(config: AnatomicalFacialConfig) -> Self {
        Self {
            config: config.sanitized(),
            jaw_deg: 0.0,
            lip_parting_mm: 0.0,
            lip_widen_mm: 0.0,
            lip_drag_mm: 0.0,
            cheek_l_mm: 0.0,
            cheek_r_mm: 0.0,
            tongue_mm: 0.0,
        }
    }

    /// Inspect the active sanitized solver configuration.
    pub fn config(&self) -> AnatomicalFacialConfig {
        self.config
    }

    /// Update solver configuration (sanitized immediately).
    pub fn set_config(&mut self, config: AnatomicalFacialConfig) {
        self.config = config.sanitized();
    }

    /// Reset all smoothed internal state back to resting zero.
    pub fn reset(&mut self) {
        self.jaw_deg = 0.0;
        self.lip_parting_mm = 0.0;
        self.lip_widen_mm = 0.0;
        self.lip_drag_mm = 0.0;
        self.cheek_l_mm = 0.0;
        self.cheek_r_mm = 0.0;
        self.tongue_mm = 0.0;
    }

    /// Convenience entry point solving directly from [`CorridorContactTelemetry`].
    pub fn solve_from_telemetry(
        &mut self,
        tel: &CorridorContactTelemetry,
        approach_weight: f32,
        dt: f32,
    ) -> AnatomicalFacialOutput {
        let input = AnatomicalFacialInput::from_corridor_telemetry(tel, approach_weight);
        self.solve(&input, dt)
    }

    /// Advance the facial synergy solver by `dt` seconds and emit clamped `@role:face.*`
    /// [`BonePoseOverride`]s with strictly unity scale (`local_scale: None`).
    pub fn solve(&mut self, input: &AnatomicalFacialInput, dt: f32) -> AnatomicalFacialOutput {
        let cfg = self.config.sanitized();
        let probe_r = sanitize_non_neg(input.effective_probe_radius_m).clamp(0.0, 0.12);
        let ant_strain = sanitize_non_neg(input.anticipated_radial_strain).clamp(0.0, 2.0);
        let rad_strain = sanitize_non_neg(input.radial_strain).clamp(0.0, 3.0);
        let depth_n = sanitize_non_neg(input.normalized_depth).clamp(0.0, 1.0);
        let approach_w = sanitize_non_neg(input.approach_weight).clamp(0.0, 1.0);
        let deep_bulge = sanitize_non_neg(input.deep_bulge_factor).clamp(0.0, 1.5);
        let radial_x = sanitize_finite(input.radial_offset_m[0]).clamp(-0.08, 0.08);
        let raw_drag_m =
            sanitize_finite(input.stroke_drag_m) + sanitize_finite(input.follow_through_m);

        // 1. Jaw opening target: smooth concave TMJ hinge response that anticipates small
        // probes gently without over-rotating `FACIAL_C_Jaw` into chin stretching (hard <= 22 deg).
        let radius_span = (cfg.jaw_full_open_radius_m - cfg.jaw_rest_clearance_m).max(0.005);
        let radius_demand =
            ((probe_r - cfg.jaw_rest_clearance_m) / radius_span).clamp(0.0, 1.0).powf(0.58);
        let active_strain = if input.entry_contact {
            rad_strain.max(ant_strain)
        } else {
            ant_strain
        };
        let strain_demand = (active_strain / 1.35).clamp(0.0, 1.0).powf(0.72);
        let open_gate = if input.entry_contact {
            1.0
        } else {
            smoothstep(0.0, 1.0, approach_w.max(ant_strain.clamp(0.0, 1.0)))
        };
        let combined_open =
            (0.55 * radius_demand + 0.38 * strain_demand + 0.10 * depth_n).clamp(0.0, 1.0);
        let target_jaw_deg =
            (cfg.max_jaw_rot_x_deg * combined_open * open_gate).clamp(0.0, MAX_JAW_ROT_X_DEG);

        // 2. Orbicularis-oris lip ring parting, corner widening, and clamped axial skin drag.
        let lip_engage = if input.entry_contact {
            (0.40 + 0.60 * depth_n).clamp(0.0, 1.0)
        } else {
            (0.52 * open_gate).clamp(0.0, 0.56)
        };
        let target_lip_parting_mm =
            (cfg.max_lip_parting_mm * combined_open * lip_engage).clamp(0.0, cfg.max_lip_parting_mm);
        let target_lip_widen_mm = (cfg.max_lip_corner_widen_mm
            * (0.65 * radius_demand + 0.35 * strain_demand).clamp(0.0, 1.0)
            * lip_engage)
            .clamp(0.0, cfg.max_lip_corner_widen_mm);
        let drag_limit_mm = cfg.max_lip_drag_mm.min(MAX_LIP_AXIAL_DRAG_MM);
        let target_lip_drag_mm = if input.entry_contact || depth_n > 0.01 {
            (raw_drag_m * 1000.0).clamp(-drag_limit_mm, drag_limit_mm)
        } else {
            0.0
        };

        // 3. Smooth bilateral & asymmetric cheek pushout (clamped <= 6 mm per bone).
        let cheek_limit_mm = cfg.max_cheek_pushout_mm.min(MAX_CHEEK_PUSHOUT_MM);
        let cheek_active = if input.entry_contact || depth_n > 0.01 {
            (0.35 * depth_n + 0.45 * deep_bulge.clamp(0.0, 1.0) + 0.20 * strain_demand)
                .clamp(0.0, 1.0)
        } else {
            0.0
        };
        let base_cheek_mm = cheek_limit_mm * 0.55 * radius_demand * cheek_active;
        // `+X` is left in `z_up_rh`, `-X` is right.
        let asym_l_mm = (radial_x.max(0.0) / 0.025).clamp(0.0, 1.0) * cheek_limit_mm * 0.75 * cheek_active;
        let asym_r_mm =
            ((-radial_x).max(0.0) / 0.025).clamp(0.0, 1.0) * cheek_limit_mm * 0.75 * cheek_active;
        let target_cheek_l_mm = (base_cheek_mm + asym_l_mm).clamp(0.0, cheek_limit_mm);
        let target_cheek_r_mm = (base_cheek_mm + asym_r_mm).clamp(0.0, cheek_limit_mm);

        // 4. Subtle tongue retraction driven by insertion depth and oral opening.
        let tongue_drive = if input.entry_contact || depth_n > 0.01 {
            (0.30 * combined_open + 0.70 * depth_n).clamp(0.0, 1.0)
        } else {
            0.20 * combined_open * open_gate
        };
        let target_tongue_mm =
            (cfg.max_tongue_retract_mm * tongue_drive).clamp(0.0, cfg.max_tongue_retract_mm);

        // Framerate-independent exponential smoothing.
        let alpha = smoothing_alpha(dt, cfg.smoothing_tau_sec);
        self.jaw_deg = lerp_sanitized(self.jaw_deg, target_jaw_deg, alpha).clamp(0.0, MAX_JAW_ROT_X_DEG);
        self.lip_parting_mm = lerp_sanitized(self.lip_parting_mm, target_lip_parting_mm, alpha)
            .clamp(0.0, cfg.max_lip_parting_mm);
        self.lip_widen_mm = lerp_sanitized(self.lip_widen_mm, target_lip_widen_mm, alpha)
            .clamp(0.0, cfg.max_lip_corner_widen_mm);
        self.lip_drag_mm = lerp_sanitized(self.lip_drag_mm, target_lip_drag_mm, alpha)
            .clamp(-drag_limit_mm, drag_limit_mm);
        self.cheek_l_mm =
            lerp_sanitized(self.cheek_l_mm, target_cheek_l_mm, alpha).clamp(0.0, cheek_limit_mm);
        self.cheek_r_mm =
            lerp_sanitized(self.cheek_r_mm, target_cheek_r_mm, alpha).clamp(0.0, cheek_limit_mm);
        self.tongue_mm = lerp_sanitized(self.tongue_mm, target_tongue_mm, alpha)
            .clamp(0.0, cfg.max_tongue_retract_mm);

        // Skip emitting overrides when completely settled at rest.
        let peak_activity = self
            .jaw_deg
            .abs()
            .max(self.lip_parting_mm.abs())
            .max(self.lip_widen_mm.abs())
            .max(self.lip_drag_mm.abs())
            .max(self.cheek_l_mm.abs())
            .max(self.cheek_r_mm.abs())
            .max(self.tongue_mm.abs());
        if peak_activity < 1e-4 {
            return AnatomicalFacialOutput::default();
        }

        let mut overrides = Vec::with_capacity(21);

        // --- A. Rigid Jaw Hinge (@role:face.jaw) ---
        let jaw_rot = Quat::from_euler(EulerRot::XYZ, self.jaw_deg.to_radians(), 0.0, 0.0).normalize();
        overrides.push(facial_override(ROLE_FACE_JAW, None, Some(jaw_rot)));

        // --- B. Cosine-Weighted Orbicularis-Oris Lip Ring ---
        // z_up_rh: +X = left, -Y = forward, +Z = up, +Y = inward/posterior.
        let part_m = self.lip_parting_mm * 0.001;
        let widen_m = self.lip_widen_mm * 0.001;
        let drag_m = self.lip_drag_mm * 0.001;
        let eversion_m = -0.22 * part_m; // slight anterior lip pout (-Y)

        // Cosine weights around the oral aperture:
        // theta = 0 (center): cos = 1.0, theta = pi/3 (lateral): cos = 0.5, theta = pi/2 (corner): cos = 0.0.
        const COS_LATERAL: f32 = 0.5;
        const SIN_LATERAL: f32 = 0.866_025_4;

        overrides.push(facial_override(
            ROLE_FACE_LIP_UPPER,
            Some(Vec3::new(0.0, drag_m + eversion_m, part_m)),
            None,
        ));
        overrides.push(facial_override(
            ROLE_FACE_LIP_UPPER_L,
            Some(Vec3::new(
                widen_m * 0.45 * SIN_LATERAL,
                0.85 * drag_m + 0.70 * eversion_m,
                part_m * COS_LATERAL,
            )),
            None,
        ));
        overrides.push(facial_override(
            ROLE_FACE_LIP_UPPER_R,
            Some(Vec3::new(
                -widen_m * 0.45 * SIN_LATERAL,
                0.85 * drag_m + 0.70 * eversion_m,
                part_m * COS_LATERAL,
            )),
            None,
        ));

        // Lower lip opening: on RAGE `sub1` facial rigs (`FACIAL_C_Mouth`), the lower lip bones
        // are siblings of `FACIAL_C_Jaw` rather than children, so rotating `FACIAL_C_Jaw` alone
        // drops the chin while leaving `FACIAL_C_LipLower` sealed shut. Couple the lower lip
        // directly to the TMJ jaw arc (~68 mm lever arm, capped at 22 mm) plus soft-tissue
        // lip parting so the oral aperture opens cleanly around the probe diameter.
        let jaw_rad = self.jaw_deg.to_radians();
        let jaw_arc_drop_m = (jaw_rad.sin() * 0.068).clamp(0.0, 0.022);
        let jaw_arc_retract_m = (1.0 - jaw_rad.cos()).max(0.0) * 0.035;
        let lower_part_m = (part_m * 0.45 + jaw_arc_drop_m).clamp(0.0, 0.026);
        overrides.push(facial_override(
            ROLE_FACE_LIP_LOWER,
            Some(Vec3::new(
                0.0,
                drag_m + eversion_m + jaw_arc_retract_m,
                -lower_part_m,
            )),
            None,
        ));
        overrides.push(facial_override(
            ROLE_FACE_LIP_LOWER_L,
            Some(Vec3::new(
                widen_m * 0.45 * SIN_LATERAL,
                0.85 * drag_m + 0.70 * eversion_m + 0.70 * jaw_arc_retract_m,
                -lower_part_m * 0.65,
            )),
            None,
        ));
        overrides.push(facial_override(
            ROLE_FACE_LIP_LOWER_R,
            Some(Vec3::new(
                -widen_m * 0.45 * SIN_LATERAL,
                0.85 * drag_m + 0.70 * eversion_m + 0.70 * jaw_arc_retract_m,
                -lower_part_m * 0.65,
            )),
            None,
        ));

        // Corners drop slightly (~28% of jaw drop) so the mouth opens smoothly rather than pinching.
        let corner_drop_m = -0.28 * jaw_arc_drop_m;
        overrides.push(facial_override(
            ROLE_FACE_LIP_CORNER_L,
            Some(Vec3::new(widen_m, 0.70 * drag_m, corner_drop_m)),
            None,
        ));
        overrides.push(facial_override(
            ROLE_FACE_LIP_CORNER_R,
            Some(Vec3::new(-widen_m, 0.70 * drag_m, corner_drop_m)),
            None,
        ));

        // --- C. Smooth Radial Cheek & Masseter Pushout (<= 6 mm per bone) ---
        let max_cheek_m = cheek_limit_mm * 0.001;
        let cl_m = self.cheek_l_mm * 0.001;
        let cr_m = self.cheek_r_mm * 0.001;

        let cheek_clusters: [(&str, &str, f32, Vec3); 4] = [
            // (left role, right role, weight, left outward unit-ish direction in z_up_rh)
            (
                ROLE_FACE_CHEEK_LOWER_L,
                ROLE_FACE_CHEEK_LOWER_R,
                1.00,
                Vec3::new(0.92, -0.35, -0.17).normalize(),
            ),
            (
                ROLE_FACE_CHEEK_INNER_L,
                ROLE_FACE_CHEEK_INNER_R,
                0.80,
                Vec3::new(0.84, -0.52, 0.14).normalize(),
            ),
            (
                ROLE_FACE_CHEEK_OUTER_L,
                ROLE_FACE_CHEEK_OUTER_R,
                0.60,
                Vec3::new(0.95, -0.25, 0.18).normalize(),
            ),
            (
                ROLE_FACE_MASSETER_L,
                ROLE_FACE_MASSETER_R,
                0.45,
                Vec3::new(0.96, 0.18, -0.20).normalize(),
            ),
        ];

        for (role_l, role_r, weight, dir_l) in cheek_clusters {
            let dir_r = Vec3::new(-dir_l.x, dir_l.y, dir_l.z);
            let mag_l = (cl_m * weight).clamp(0.0, max_cheek_m);
            let mag_r = (cr_m * weight).clamp(0.0, max_cheek_m);
            overrides.push(facial_override(role_l, Some(dir_l * mag_l), None));
            overrides.push(facial_override(role_r, Some(dir_r * mag_r), None));
        }

        // --- D. Subtle Graded Tongue Retraction (tongue..tongue_4) ---
        let tongue_m = self.tongue_mm * 0.001;
        let tongue_chain: [(&str, f32, f32); 4] = [
            (ROLE_FACE_TONGUE, 0.45, -2.5),
            (ROLE_FACE_TONGUE_2, 0.70, -3.5),
            (ROLE_FACE_TONGUE_3, 0.90, -4.0),
            (ROLE_FACE_TONGUE_4, 1.00, -4.5),
        ];
        let tongue_norm = if cfg.max_tongue_retract_mm > 1e-4 {
            (self.tongue_mm / cfg.max_tongue_retract_mm).clamp(0.0, 1.0)
        } else {
            0.0
        };
        for (role, w, pitch_deg) in tongue_chain {
            let trans = Vec3::new(0.0, tongue_m * w, -0.25 * tongue_m * w);
            let rot = Quat::from_euler(EulerRot::XYZ, (pitch_deg * tongue_norm).to_radians(), 0.0, 0.0)
                .normalize();
            overrides.push(facial_override(role, Some(trans), Some(rot)));
        }

        AnatomicalFacialOutput {
            overrides,
            jaw_rot_x_deg: self.jaw_deg,
            lip_parting_mm: self.lip_parting_mm,
            lip_corner_widen_mm: self.lip_widen_mm,
            lip_axial_drag_mm: self.lip_drag_mm,
            cheek_pushout_l_mm: self.cheek_l_mm,
            cheek_pushout_r_mm: self.cheek_r_mm,
            tongue_retract_mm: self.tongue_mm,
        }
    }
}

/// Construct a `@role:face.*` [`BonePoseOverride`] enforcing the hard unity-scale invariant
/// (`local_scale: None`).
#[inline]
fn facial_override(
    role: &str,
    local_translation: Option<Vec3>,
    local_rotation: Option<Quat>,
) -> BonePoseOverride {
    BonePoseOverride {
        bone_id: resolve_bone_id(role),
        local_translation: local_translation
            .map(|v| if v.is_finite() { v.to_array() } else { [0.0; 3] }),
        local_rotation: local_rotation.map(|q| {
            if q.is_finite() {
                q.normalize().to_array()
            } else {
                Quat::IDENTITY.to_array()
            }
        }),
        local_scale: None,
        weight: 1.0,
    }
}

#[inline]
fn sanitize_finite(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

#[inline]
fn sanitize_non_neg(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        0.0
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn smoothing_alpha(dt: f32, tau_sec: f32) -> f32 {
    if !dt.is_finite() || dt <= 0.0 {
        return 1.0;
    }
    if !tau_sec.is_finite() || tau_sec <= 1e-5 {
        return 1.0;
    }
    (1.0 - (-dt / tau_sec).exp()).clamp(0.0, 1.0)
}

#[inline]
fn lerp_sanitized(curr: f32, target: f32, alpha: f32) -> f32 {
    let c = sanitize_finite(curr);
    let t = sanitize_finite(target);
    let out = c + (t - c) * alpha.clamp(0.0, 1.0);
    sanitize_finite(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_input_emits_no_overrides() {
        let mut solver = AnatomicalFacialSolver::default();
        let out = solver.solve(&AnatomicalFacialInput::default(), 1.0 / 60.0);
        assert!(out.overrides.is_empty());
        assert_eq!(out.jaw_rot_x_deg, 0.0);
    }

    #[test]
    fn jaw_hinge_opens_smoothly_within_0_to_38_deg_and_never_scales() {
        let mut solver = AnatomicalFacialSolver::new(AnatomicalFacialConfig {
            smoothing_tau_sec: 0.0,
            ..AnatomicalFacialConfig::default()
        });

        // Pre-contact anticipation driven by probe radius + anticipated_radial_strain.
        let approach_in = AnatomicalFacialInput {
            effective_probe_radius_m: 0.024,
            anticipated_radial_strain: 0.75,
            approach_weight: 0.8,
            ..AnatomicalFacialInput::default()
        };
        let approach_out = solver.solve(&approach_in, 1.0 / 60.0);
        assert!(approach_out.jaw_rot_x_deg > 5.0 && approach_out.jaw_rot_x_deg <= MAX_JAW_ROT_X_DEG);

        // 12 mm bottle cap opens anatomically (6..16 deg) rather than over-stretching the chin.
        let bottle_cap_in = AnatomicalFacialInput {
            effective_probe_radius_m: 0.012,
            anticipated_radial_strain: 0.5,
            radial_strain: 0.55,
            normalized_depth: 0.4,
            entry_contact: true,
            approach_weight: 1.0,
            ..AnatomicalFacialInput::default()
        };
        let bottle_cap_out = solver.solve(&bottle_cap_in, 1.0 / 60.0);
        assert!(
            (6.0..=16.0).contains(&bottle_cap_out.jaw_rot_x_deg),
            "12 mm bottle cap must open naturally (6..16 deg), got {:.2}",
            bottle_cap_out.jaw_rot_x_deg
        );

        // Extreme probe radius and strain must still clamp strictly <= 20 deg default (<= 22 deg hard cap).
        let extreme_in = AnatomicalFacialInput {
            effective_probe_radius_m: 0.15,
            anticipated_radial_strain: 5.0,
            radial_strain: 5.0,
            normalized_depth: 1.0,
            entry_contact: true,
            stroke_drag_m: 0.05,
            follow_through_m: 0.05,
            deep_bulge_factor: 2.0,
            radial_offset_m: [0.05, 0.0],
            approach_weight: 1.0,
        };
        let extreme_out = solver.solve(&extreme_in, 1.0 / 60.0);
        assert!(
            extreme_out.jaw_rot_x_deg <= MAX_JAW_ROT_X_DEG + 1e-4
                && extreme_out.jaw_rot_x_deg >= 19.5,
            "jaw angle must clamp to AnatomicalFacialConfig::max_jaw_rot_x_deg (<= 22 deg), got {}",
            extreme_out.jaw_rot_x_deg
        );
        assert!(extreme_out.lip_axial_drag_mm.abs() <= 10.0 + 1e-4);
        assert!(extreme_out.cheek_pushout_l_mm <= 6.0 + 1e-4);
        assert!(extreme_out.cheek_pushout_r_mm <= 6.0 + 1e-4);

        // Hard invariant: EVERY emitted override must have `local_scale: None`.
        assert_eq!(extreme_out.overrides.len(), 21);
        for ov in &extreme_out.overrides {
            assert_eq!(
                ov.local_scale, None,
                "facial bone {} violated unity-scale invariant",
                ov.bone_id
            );
        }
    }

    #[test]
    fn orbicularis_oris_cosine_parting_and_asymmetric_cheek_pushout() {
        let mut solver = AnatomicalFacialSolver::new(AnatomicalFacialConfig {
            smoothing_tau_sec: 0.0,
            ..AnatomicalFacialConfig::default()
        });
        let input = AnatomicalFacialInput {
            effective_probe_radius_m: 0.026,
            anticipated_radial_strain: 1.0,
            radial_strain: 1.1,
            normalized_depth: 0.75,
            entry_contact: true,
            radial_offset_m: [0.020, 0.0], // shifted left (+X)
            stroke_drag_m: 0.008,
            follow_through_m: 0.005, // sum 13 mm -> must clamp to 10 mm
            deep_bulge_factor: 0.9,
            approach_weight: 1.0,
        };
        let out = solver.solve(&input, 1.0 / 60.0);

        // Axial lip drag clamped to <= 10 mm.
        assert!((out.lip_axial_drag_mm - 10.0).abs() < 1e-4);

        // Center upper lip parts more vertically than lateral upper lip (cosine weighting: 1.0 vs 0.5).
        let lip_up = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_UPPER))
            .unwrap();
        let lip_up_l = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_UPPER_L))
            .unwrap();
        let z_center = lip_up.local_translation.unwrap()[2];
        let z_lat = lip_up_l.local_translation.unwrap()[2];
        assert!(z_center > z_lat && (z_lat / z_center - 0.5).abs() < 1e-4);

        // Lip corners widen symmetrically in +/-X.
        let corner_l = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_CORNER_L))
            .unwrap();
        let corner_r = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_CORNER_R))
            .unwrap();
        assert!(corner_l.local_translation.unwrap()[0] > 0.0);
        assert!(
            (corner_l.local_translation.unwrap()[0] + corner_r.local_translation.unwrap()[0]).abs()
                < 1e-6
        );

        // Asymmetric cheek pushout: +X offset boosts left cheek more than right, both <= 6 mm.
        assert!(out.cheek_pushout_l_mm > out.cheek_pushout_r_mm);
        assert!(out.cheek_pushout_l_mm <= 6.0 + 1e-4);
        for role in [
            ROLE_FACE_CHEEK_LOWER_L,
            ROLE_FACE_CHEEK_LOWER_R,
            ROLE_FACE_CHEEK_INNER_L,
            ROLE_FACE_CHEEK_INNER_R,
            ROLE_FACE_CHEEK_OUTER_L,
            ROLE_FACE_CHEEK_OUTER_R,
            ROLE_FACE_MASSETER_L,
            ROLE_FACE_MASSETER_R,
        ] {
            let ov = out
                .overrides
                .iter()
                .find(|o| o.bone_id == resolve_bone_id(role))
                .unwrap();
            let disp = Vec3::from_array(ov.local_translation.unwrap()).length();
            assert!(
                disp <= 0.006 + 1e-6,
                "cheek bone {role} exceeded 6 mm pushout: {:.4} m",
                disp
            );
            assert_eq!(ov.local_scale, None);
        }

        // Graded tongue retraction increases monotonically from tongue -> tongue_4.
        let t1 = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_TONGUE))
            .unwrap()
            .local_translation
            .unwrap()[1];
        let t4 = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_TONGUE_4))
            .unwrap()
            .local_translation
            .unwrap()[1];
        assert!(t1 > 0.0 && t4 > t1);
    }

    #[test]
    fn lower_lip_follows_jaw_arc_on_sibling_parented_facial_rigs() {
        let mut solver = AnatomicalFacialSolver::new(AnatomicalFacialConfig {
            smoothing_tau_sec: 0.0,
            ..AnatomicalFacialConfig::default()
        });
        let bottle_in = AnatomicalFacialInput {
            effective_probe_radius_m: 0.012,
            anticipated_radial_strain: 0.5,
            radial_strain: 0.55,
            normalized_depth: 0.5,
            entry_contact: true,
            approach_weight: 1.0,
            ..AnatomicalFacialInput::default()
        };
        let out = solver.solve(&bottle_in, 1.0 / 60.0);
        let upper_z = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_UPPER))
            .unwrap()
            .local_translation
            .unwrap()[2];
        let lower_z = out
            .overrides
            .iter()
            .find(|o| o.bone_id == resolve_bone_id(ROLE_FACE_LIP_LOWER))
            .unwrap()
            .local_translation
            .unwrap()[2];
        let total_aperture_mm = (upper_z - lower_z) * 1000.0;
        assert!(
            lower_z < -0.010,
            "lower lip must drop >= 10 mm with the jaw arc for a 24 mm bottle neck, got {:.2} mm",
            lower_z * 1000.0
        );
        assert!(
            (15.0..=32.0).contains(&total_aperture_mm),
            "total oral lip aperture must fit 24 mm bottle neck cleanly, got {:.2} mm",
            total_aperture_mm
        );
    }

    #[test]
    fn is_facial_bone_name_detects_roles_and_engine_prefixes() {
        assert!(is_facial_bone_name("@role:face.jaw"));
        assert!(is_facial_bone_name("@role:face.cheek_lower_l"));
        assert!(is_facial_bone_name("FACIAL_C_Jaw"));
        assert!(is_facial_bone_name("FB_Jaw_000"));
        assert!(is_facial_bone_name("FACE_LipUpper"));
        assert!(!is_facial_bone_name("SKEL_Head"));
        assert!(!is_facial_bone_name("@role:aux.chest_l"));
    }
}
