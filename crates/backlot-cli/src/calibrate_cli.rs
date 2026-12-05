use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_bridge::{quantize_mm_5, write_file_atomic, SkeletonMetrics};
use backlot_stage::{
    body_proxy::is_valid_contact_part,
    classify_aux_bone_role, parse_body_profile_toml, BodyMetricsMmSpec, BodyProfileMatch,
    BodyProfileMeta, BodyProfileSpec, BoneNameOrList, DirectionalBodyMetricsMm, GarmentRefitConfig,
    GarmentRefitMode, GarmentRefitParams, LintIssue, LintSeverity, SocketKind, SocketSpec,
    WeightMorphSpec,
};
use serde::Deserialize;

use crate::diagnostics::{
    extract_source_span_from_offset, find_source_span_for_needle, Diagnostic, DiagnosticReport,
    OutputFormat, Severity,
};

const MAX_MESH_INPUT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpAxisMode {
    Auto,
    Y,
    Z,
}

impl UpAxisMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "y" | "y_up" | "yup" => Some(Self::Y),
            "z" | "z_up" | "zup" => Some(Self::Z),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CalibrateOptions {
    pub body_id: Option<String>,
    pub name: Option<String>,
    pub version: String,
    pub up_axis: UpAxisMode,
    pub scale_override: Option<f32>,
}

impl Default for CalibrateOptions {
    fn default() -> Self {
        Self {
            body_id: None,
            name: None,
            version: "1.0.0".to_string(),
            up_axis: UpAxisMode::Auto,
            scale_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CalibrationSummary {
    pub spec: BodyProfileSpec,
    pub detected_up_axis: &'static str,
    pub applied_scale: f32,
    pub vertex_count: usize,
    pub aux_bone_count: usize,
}

/// Pure-Rust Wavefront `.obj` vertex parser (`v x y z [w]`, zero external deps).
pub fn parse_obj_vertices(obj_text: &str) -> Result<Vec<[f32; 3]>, String> {
    let mut verts = Vec::new();
    for line in obj_text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("v ") && !trimmed.starts_with("v\t") {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some("v") = parts.next() else {
            continue;
        };
        let (Some(xs), Some(ys), Some(zs)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let (Ok(x), Ok(y), Ok(z)) = (xs.parse::<f32>(), ys.parse::<f32>(), zs.parse::<f32>()) else {
            continue;
        };
        if x.is_finite() && y.is_finite() && z.is_finite() {
            verts.push([x, y, z]);
        }
    }
    if verts.len() < 8 {
        return Err(format!(
            "OBJ mesh contains too few valid `v x y z` vertices (found {}, expected >= 8)",
            verts.len()
        ));
    }
    Ok(verts)
}

fn percentile_sorted(sorted: &[f32], pct: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx_f = pct.clamp(0.0, 1.0) * (sorted.len() - 1) as f32;
    let i0 = (idx_f.floor() as usize).min(sorted.len() - 1);
    let i1 = (i0 + 1).min(sorted.len() - 1);
    let frac = (idx_f - i0 as f32).clamp(0.0, 1.0);
    sorted[i0] + (sorted[i1] - sorted[i0]) * frac
}

fn percentile_95(mut vals: Vec<f32>) -> Option<f32> {
    vals.retain(|v| v.is_finite());
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(f32::total_cmp);
    Some(percentile_sorted(&vals, 0.95))
}

fn median_val(mut vals: Vec<f32>) -> Option<f32> {
    vals.retain(|v| v.is_finite());
    if vals.is_empty() {
        return None;
    }
    vals.sort_by(f32::total_cmp);
    Some(percentile_sorted(&vals, 0.50))
}

fn quantize_clamped_mm(meters: f32, lo: u16, hi: u16) -> u16 {
    if !meters.is_finite() {
        return quantize_mm_5(lo);
    }
    let mm = (meters * 1000.0).round().clamp(lo as f32, hi as f32) as u16;
    quantize_mm_5(mm).clamp(lo, hi)
}

/// Normalize raw mesh vertices into canonical Backlot `z_up_rh` meters (`-Y` forward, `+Z` up, floor at `Z=0`)
/// and measure anatomical height bands at the 95th percentile.
pub fn calibrate_vertices_to_metrics(
    raw_verts: &[[f32; 3]],
    up_axis_mode: UpAxisMode,
    scale_override: Option<f32>,
) -> Result<(BodyMetricsMmSpec, &'static str, f32), String> {
    if raw_verts.len() < 8 {
        return Err("at least 8 finite vertices are required for mesh calibration".into());
    }

    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
    for &[x, y, z] in raw_verts {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
        min_z = min_z.min(z);
        max_z = max_z.max(z);
    }
    let span_y = (max_y - min_y).max(0.0);
    let span_z = (max_z - min_z).max(0.0);

    let use_y_up = match up_axis_mode {
        UpAxisMode::Auto => span_y > span_z * 1.15,
        UpAxisMode::Y => true,
        UpAxisMode::Z => false,
    };
    let detected_up_axis = if use_y_up { "y" } else { "z" };

    // Rotate Y-up right-handed OBJ (+Y up, +Z forward) by +90 deg around X -> (+Z up, -Y forward).
    let mut mapped: Vec<[f32; 3]> = raw_verts
        .iter()
        .map(|&[x, y, z]| if use_y_up { [x, -z, y] } else { [x, y, z] })
        .collect();

    let (mut z_lo, mut z_hi) = (f32::INFINITY, f32::NEG_INFINITY);
    for v in &mapped {
        z_lo = z_lo.min(v[2]);
        z_hi = z_hi.max(v[2]);
    }
    let raw_height = (z_hi - z_lo).max(1e-5);

    let scale = if let Some(ov) = scale_override {
        if !ov.is_finite() || ov <= 0.0 {
            return Err(format!("invalid --scale `{ov}`: must be finite and > 0"));
        }
        ov
    } else if raw_height > 300.0 {
        0.001 // millimeters -> meters
    } else if raw_height > 35.0 {
        0.01 // centimeters -> meters
    } else if raw_height > 10.0 {
        0.0254 // inches -> meters
    } else if raw_height > 3.2 {
        1.75 / raw_height // custom decimeter units -> ~1.75m humanoid
    } else {
        1.0 // already meters
    };

    for v in &mut mapped {
        v[0] *= scale;
        v[1] *= scale;
        v[2] = (v[2] - z_lo) * scale;
    }

    let total_h = (raw_height * scale).clamp(0.85, 2.50);

    // Center X cleanly around torso midline; preserve authored Y=0 spine axis when the mesh origin
    // already sits inside the torso cross-section, otherwise recenter using the upper-spine/neck core.
    let torso_x: Vec<f32> = mapped
        .iter()
        .filter(|v| v[2] >= total_h * 0.45 && v[2] <= total_h * 0.85)
        .map(|v| v[0])
        .collect();
    let cx = median_val(torso_x).unwrap_or(0.0);

    let core_y: Vec<f32> = mapped
        .iter()
        .filter(|v| {
            v[2] >= total_h * 0.45
                && v[2] <= total_h * 0.85
                && (v[0] - cx).abs() <= total_h * 0.18
        })
        .map(|v| v[1])
        .collect();
    let y_min_core = core_y.iter().copied().fold(f32::INFINITY, f32::min);
    let y_max_core = core_y.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let origin_inside_torso = y_min_core < -0.02 && y_max_core > 0.02 && cx.abs() < 0.20;
    let cy = if origin_inside_torso {
        0.0
    } else {
        // Neck / upper-spine band has minimal anterior/posterior soft-tissue protrusion bias.
        let neck_y: Vec<f32> = mapped
            .iter()
            .filter(|v| {
                v[2] >= total_h * 0.80
                    && v[2] <= total_h * 0.88
                    && (v[0] - cx).abs() <= total_h * 0.14
            })
            .map(|v| v[1])
            .collect();
        median_val(neck_y)
            .or_else(|| median_val(core_y))
            .unwrap_or(0.0)
    };

    for v in &mut mapped {
        v[0] -= cx;
        v[1] -= cy;
    }

    // Helper: slice torso band [z0..z1] within |x| <= max_abs_x and extract 95th-percentile
    // anterior (-Y), posterior (+Y), and full lateral width (±X).
    let measure_torso_band =
        |z0_frac: f32, z1_frac: f32, max_x_frac: f32| -> (Option<f32>, Option<f32>, Option<f32>) {
            let z0 = total_h * z0_frac;
            let z1 = total_h * z1_frac;
            let max_x = total_h * max_x_frac;
            let mut ant = Vec::new();
            let mut post = Vec::new();
            let mut pos_x = Vec::new();
            let mut neg_x = Vec::new();
            for v in &mapped {
                if v[2] >= z0 && v[2] <= z1 && v[0].abs() <= max_x {
                    if v[1] <= 0.0 {
                        ant.push(-v[1]);
                    }
                    if v[1] >= 0.0 {
                        post.push(v[1]);
                    }
                    if v[0] >= 0.0 {
                        pos_x.push(v[0]);
                    } else {
                        neg_x.push(-v[0]);
                    }
                }
            }
            let width = match (percentile_95(pos_x), percentile_95(neg_x)) {
                (Some(l), Some(r)) => Some(l + r),
                (Some(l), None) => Some(l * 2.0),
                (None, Some(r)) => Some(r * 2.0),
                (None, None) => None,
            };
            (percentile_95(ant), percentile_95(post), width)
        };

    // Baseline proportions derived from standing height for safe fallbacks when a partial mesh
    // omits certain bands.
    let pelvis_h = total_h * 0.530;
    let shoulder_h = total_h * 0.818;
    let upper_leg = total_h * 0.255;
    let lower_leg = total_h * 0.250;

    let (pel_ant, pel_post, hip_w) = measure_torso_band(0.46, 0.56, 0.24);
    let (bel_ant, bel_post, waist_w) = measure_torso_band(0.56, 0.67, 0.22);
    let (ch_ant, ch_post, chest_w) = measure_torso_band(0.68, 0.79, 0.23);

    // Shoulder width & arm span detection (distinguishing T-pose/A-pose from narrow standing mesh).
    let (sh_span_full, sh_torso_w) = {
        let mut all_x = Vec::new();
        let mut torso_pos_x = Vec::new();
        let mut torso_neg_x = Vec::new();
        for v in &mapped {
            if v[2] >= total_h * 0.74 && v[2] <= total_h * 0.86 {
                all_x.push(v[0]);
                if v[0].abs() <= total_h * 0.27 {
                    if v[0] >= 0.0 {
                        torso_pos_x.push(v[0]);
                    } else {
                        torso_neg_x.push(-v[0]);
                    }
                }
            }
        }
        let span = if all_x.len() >= 2 {
            let lo = all_x.iter().copied().fold(f32::INFINITY, f32::min);
            let hi = all_x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            Some((hi - lo).max(0.0))
        } else {
            None
        };
        let tw = match (percentile_95(torso_pos_x), percentile_95(torso_neg_x)) {
            (Some(l), Some(r)) => Some(l + r),
            _ => None,
        };
        (span, tw)
    };

    let chest_width_m = ch_ant
        .and(chest_w)
        .or(chest_w)
        .unwrap_or(total_h * 0.205);
    let shoulder_width_m = sh_torso_w
        .unwrap_or(chest_width_m * 1.12)
        .max(chest_width_m);
    let arm_span_m = match sh_span_full {
        Some(span) if span > total_h * 0.65 => span.clamp(total_h * 0.75, total_h * 1.20),
        _ => total_h * 1.005,
    };

    // Arm radius: look laterally outside the torso silhouette across upper-arm height band.
    let torso_half_w = (chest_width_m * 0.5).max(0.14);
    let arm_radius_m = {
        let mut radii = Vec::new();
        for side_sign in [-1.0_f32, 1.0_f32] {
            let arm_pts: Vec<[f32; 3]> = mapped
                .iter()
                .copied()
                .filter(|v| {
                    v[2] >= total_h * 0.50
                        && v[2] <= total_h * 0.83
                        && v[0] * side_sign > torso_half_w + 0.025
                })
                .collect();
            if arm_pts.len() >= 6 {
                let x_span = arm_pts.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max)
                    - arm_pts.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
                let z_span = arm_pts.iter().map(|p| p[2]).fold(f32::NEG_INFINITY, f32::max)
                    - arm_pts.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
                let cy_arm = median_val(arm_pts.iter().map(|p| p[1]).collect()).unwrap_or(0.0);
                if x_span >= z_span {
                    // Horizontal T-pose arm: measure cross-sectional radius in Y-Z plane.
                    let cz_arm =
                        median_val(arm_pts.iter().map(|p| p[2]).collect()).unwrap_or(total_h * 0.78);
                    let dists: Vec<f32> = arm_pts
                        .iter()
                        .map(|p| (p[1] - cy_arm).hypot(p[2] - cz_arm))
                        .collect();
                    if let Some(r) = percentile_95(dists) {
                        radii.push(r);
                    }
                } else {
                    // Hanging A-pose / relaxed arm: measure cross-sectional radius in X-Y plane.
                    let cx_arm = median_val(arm_pts.iter().map(|p| p[0]).collect()).unwrap_or(0.0);
                    let dists: Vec<f32> = arm_pts
                        .iter()
                        .map(|p| (p[0] - cx_arm).hypot(p[1] - cy_arm))
                        .collect();
                    if let Some(r) = percentile_95(dists) {
                        radii.push(r);
                    }
                }
            }
        }
        if radii.is_empty() {
            total_h * 0.029
        } else {
            radii.iter().sum::<f32>() / radii.len() as f32
        }
    };

    // Thigh radius: split left/right legs in z in [0.30*H, 0.45*H] and take 95th-percentile radius.
    let thigh_radius_m = {
        let mut radii = Vec::new();
        for side_sign in [-1.0_f32, 1.0_f32] {
            let leg_pts: Vec<[f32; 3]> = mapped
                .iter()
                .copied()
                .filter(|v| {
                    v[2] >= total_h * 0.30
                        && v[2] <= total_h * 0.45
                        && v[0] * side_sign > 0.005
                        && v[0].abs() <= total_h * 0.26
                })
                .collect();
            if leg_pts.len() >= 6 {
                let cx_l = median_val(leg_pts.iter().map(|p| p[0]).collect()).unwrap_or(0.0);
                let cy_l = median_val(leg_pts.iter().map(|p| p[1]).collect()).unwrap_or(0.0);
                let dists: Vec<f32> = leg_pts
                    .iter()
                    .map(|p| (p[0] - cx_l).hypot(p[1] - cy_l))
                    .collect();
                if let Some(r) = percentile_95(dists) {
                    radii.push(r);
                }
            }
        }
        if radii.is_empty() {
            total_h * 0.049
        } else {
            radii.iter().sum::<f32>() / radii.len() as f32
        }
    };

    let chest_anterior_mm = quantize_clamped_mm(ch_ant.unwrap_or(total_h * 0.080), 30, 450);
    let chest_posterior_mm = quantize_clamped_mm(ch_post.unwrap_or(total_h * 0.062), 30, 350);
    let chest_width_mm = quantize_clamped_mm(chest_width_m, 140, 750);

    let belly_anterior_mm = quantize_clamped_mm(bel_ant.unwrap_or(total_h * 0.075), 30, 500);
    let belly_posterior_mm = quantize_clamped_mm(bel_post.unwrap_or(total_h * 0.060), 30, 350);
    let waist_width_mm = quantize_clamped_mm(waist_w.unwrap_or(total_h * 0.185), 140, 750);

    let pelvis_anterior_mm = quantize_clamped_mm(pel_ant.unwrap_or(total_h * 0.065), 30, 400);
    let pelvis_posterior_mm = quantize_clamped_mm(pel_post.unwrap_or(total_h * 0.078), 30, 450);
    let hip_width_mm = quantize_clamped_mm(hip_w.unwrap_or(total_h * 0.210), 140, 750);

    let arm_radius_mm = quantize_clamped_mm(arm_radius_m, 25, 150);
    let thigh_radius_mm = quantize_clamped_mm(thigh_radius_m, 40, 200);

    let metrics = BodyMetricsMmSpec {
        pelvis_height_mm: Some(quantize_clamped_mm(pelvis_h, 450, 1350)),
        shoulder_height_mm: Some(quantize_clamped_mm(shoulder_h, 750, 2050)),
        shoulder_width_mm: Some(quantize_clamped_mm(shoulder_width_m, 200, 780)),
        arm_span_mm: Some(quantize_clamped_mm(arm_span_m, 800, 2400)),
        upper_leg_mm: Some(quantize_clamped_mm(upper_leg, 200, 700)),
        lower_leg_mm: Some(quantize_clamped_mm(lower_leg, 200, 700)),
        heel_offset_mm: Some(25),
        chest_anterior_mm: Some(chest_anterior_mm),
        chest_posterior_mm: Some(chest_posterior_mm),
        chest_width_mm: Some(chest_width_mm),
        chest_depth_mm: None,
        belly_anterior_mm: Some(belly_anterior_mm),
        belly_posterior_mm: Some(belly_posterior_mm),
        waist_width_mm: Some(waist_width_mm),
        belly_depth_mm: None,
        pelvis_anterior_mm: Some(pelvis_anterior_mm),
        pelvis_posterior_mm: Some(pelvis_posterior_mm),
        hip_width_mm: Some(hip_width_mm),
        pelvis_depth_mm: None,
        arm_radius_mm: Some(arm_radius_mm),
        thigh_radius_mm: Some(thigh_radius_mm),
        limb_radius_mm: None,
    };

    Ok((metrics, detected_up_axis, scale))
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum JsonBoneEntry {
    Name(String),
    Obj {
        name: String,
        #[serde(default)]
        pos: Option<[f32; 3]>,
        #[serde(default)]
        world_pos: Option<[f32; 3]>,
    },
}

#[derive(Debug, Deserialize)]
struct JsonCapsuleEntry {
    #[serde(default)]
    center: [f32; 3],
    #[serde(default)]
    radius_m: f32,
    #[serde(default)]
    half_height_m: f32,
}

#[derive(Debug, Default, Deserialize)]
struct BoundsJsonInput {
    #[serde(default)]
    body_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    vertices: Vec<[f32; 3]>,
    #[serde(default)]
    bones: Vec<JsonBoneEntry>,
    #[serde(default)]
    capsules: Vec<JsonCapsuleEntry>,
    #[serde(default)]
    bounds: Vec<JsonCapsuleEntry>,
    #[serde(default)]
    metrics_mm: Option<BodyMetricsMmSpec>,
    #[serde(rename = "match", default)]
    matcher: Option<BodyProfileMatch>,
}

/// Auto-classify an iterable of bone names into canonical `[aux_bones]` entries using
/// `backlot_stage::classify_aux_bone_role`.
pub fn populate_aux_bones<'a>(
    bone_names: impl IntoIterator<Item = &'a str>,
) -> BTreeMap<String, BoneNameOrList> {
    let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for raw in bone_names {
        let trimmed = raw.trim();
        if let Some(role) = classify_aux_bone_role(trimmed) {
            let list = grouped.entry(role.to_string()).or_default();
            if !list.iter().any(|existing| existing == trimmed) {
                list.push(trimmed.to_string());
            }
        }
    }
    let mut out = BTreeMap::new();
    for (role, mut names) in grouped {
        names.sort();
        if names.len() == 1 {
            out.insert(role, BoneNameOrList::Single(names.remove(0)));
        } else if !names.is_empty() {
            out.insert(role, BoneNameOrList::List(names));
        }
    }
    out
}

fn sanitize_body_id(raw: &str) -> String {
    let mut slug: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let trimmed = slug.trim_matches(|c| c == '.' || c == '-');
    if trimmed.is_empty() {
        "custom.calibrated-body".to_string()
    } else if trimmed.contains('.') {
        trimmed.to_string()
    } else {
        format!("custom.{trimmed}")
    }
}

fn synthesize_vertices_from_capsules(capsules: &[JsonCapsuleEntry]) -> Vec<[f32; 3]> {
    let mut pts = Vec::new();
    for c in capsules {
        if !c.center.iter().all(|v| v.is_finite()) || !c.radius_m.is_finite() || c.radius_m <= 0.0 {
            continue;
        }
        let r = c.radius_m.clamp(0.01, 0.5);
        let hh = if c.half_height_m.is_finite() {
            c.half_height_m.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let [cx, cy, cz] = c.center;
        for dz in [-hh, 0.0, hh] {
            for &(dx, dy) in &[
                (r, 0.0),
                (-r, 0.0),
                (0.0, r),
                (0.0, -r),
                (r * 0.707, r * 0.707),
                (-r * 0.707, r * 0.707),
                (r * 0.707, -r * 0.707),
                (-r * 0.707, -r * 0.707),
            ] {
                pts.push([cx + dx, cy + dy, cz + dz]);
            }
        }
        pts.push([cx, cy, cz + hh + r]);
        pts.push([cx, cy, cz - hh - r]);
    }
    pts
}

/// Calibrate a `.obj` mesh or `.json` skeleton/bounds dump into a complete [`BodyProfileSpec`].
pub fn calibrate_file(path: &Path, opts: &CalibrateOptions) -> Result<CalibrationSummary, String> {
    let meta = fs::metadata(path).map_err(|e| format!("failed to stat `{}`: {e}", path.display()))?;
    if meta.len() > MAX_MESH_INPUT_BYTES {
        return Err(format!(
            "input `{}` exceeds maximum size of {} bytes",
            path.display(),
            MAX_MESH_INPUT_BYTES
        ));
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("failed to read `{}`: {e}", path.display()))?;

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("calibrated_body");
    let default_body_id = sanitize_body_id(stem);
    let default_name = stem.replace(['_', '-'], " ");

    let is_json = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
        || content.trim_start().starts_with('{');

    if is_json {
        let parsed: BoundsJsonInput = serde_json::from_str(&content)
            .map_err(|e| format!("failed to parse JSON bounds/skeleton input: {e}"))?;

        let bone_names: Vec<String> = parsed
            .bones
            .iter()
            .map(|b| match b {
                JsonBoneEntry::Name(n) => n.clone(),
                JsonBoneEntry::Obj { name, .. } => name.clone(),
            })
            .collect();
        let aux_bones = populate_aux_bones(bone_names.iter().map(String::as_str));

        let mut verts = parsed.vertices;
        if verts.len() < 8 {
            let mut caps = parsed.capsules;
            caps.extend(parsed.bounds);
            let synth = synthesize_vertices_from_capsules(&caps);
            if synth.len() >= 8 {
                verts = synth;
            }
        }
        if verts.len() < 8 {
            // Fall back to bone world positions if present.
            let bone_pts: Vec<[f32; 3]> = parsed
                .bones
                .iter()
                .filter_map(|b| match b {
                    JsonBoneEntry::Obj { pos, world_pos, .. } => world_pos.or(*pos),
                    JsonBoneEntry::Name(_) => None,
                })
                .filter(|p| p.iter().all(|v| v.is_finite()))
                .collect();
            if bone_pts.len() >= 8 {
                verts = bone_pts;
            }
        }

        let (mut metrics_mm, detected_up_axis, applied_scale) = if verts.len() >= 8 {
            calibrate_vertices_to_metrics(&verts, opts.up_axis, opts.scale_override)?
        } else {
            let avg = SkeletonMetrics::preset_average();
            let dir = DirectionalBodyMetricsMm::from_skeleton_metrics(avg);
            (
                BodyMetricsMmSpec {
                    pelvis_height_mm: Some(avg.pelvis_height_mm),
                    shoulder_height_mm: Some(avg.shoulder_height_mm),
                    shoulder_width_mm: Some(dir.shoulder_width_mm),
                    arm_span_mm: Some(avg.arm_span_mm),
                    upper_leg_mm: Some(avg.upper_leg_mm),
                    lower_leg_mm: Some(avg.lower_leg_mm),
                    heel_offset_mm: Some(avg.heel_offset_mm),
                    chest_anterior_mm: Some(dir.chest_anterior_mm),
                    chest_posterior_mm: Some(dir.chest_posterior_mm),
                    chest_width_mm: Some(dir.chest_width_mm),
                    belly_anterior_mm: Some(dir.belly_anterior_mm),
                    belly_posterior_mm: Some(dir.belly_posterior_mm),
                    waist_width_mm: Some(dir.waist_width_mm),
                    pelvis_anterior_mm: Some(dir.pelvis_anterior_mm),
                    pelvis_posterior_mm: Some(dir.pelvis_posterior_mm),
                    hip_width_mm: Some(dir.hip_width_mm),
                    arm_radius_mm: Some(dir.arm_radius_mm),
                    thigh_radius_mm: Some(dir.thigh_radius_mm),
                    ..Default::default()
                },
                "z",
                opts.scale_override.unwrap_or(1.0),
            )
        };

        if let Some(ov) = parsed.metrics_mm {
            merge_metrics_overrides(&mut metrics_mm, &ov);
        }

        let body_id = opts
            .body_id
            .clone()
            .or(parsed.body_id)
            .map(|s| sanitize_body_id(&s))
            .unwrap_or(default_body_id);
        let name = opts
            .name
            .clone()
            .or(parsed.name)
            .unwrap_or(default_name);

        let aux_bone_count = aux_bones.len();
        let spec = BodyProfileSpec {
            schema_version: 1,
            body: BodyProfileMeta {
                id: body_id,
                name,
                version: opts.version.clone(),
                description: Some(format!(
                    "Auto-calibrated from {} ({} vertices, {} aux role(s))",
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("bounds.json"),
                    verts.len(),
                    aux_bone_count
                )),
            },
            matcher: parsed.matcher.unwrap_or_default(),
            metrics_mm,
            weight_morph: WeightMorphSpec::default(),
            aux_bones,
            sockets: BTreeMap::new(),
            custom_landmarks: BTreeMap::new(),
            soft_tissue_profiles: BTreeMap::new(),
            spring_bones: Vec::new(),
            sdf_overrides: BTreeMap::new(),
            garment_refit: GarmentRefitConfig::default(),
            body_swap: None,
            material_feedback: None,
        };
        return Ok(CalibrationSummary {
            spec,
            detected_up_axis,
            applied_scale,
            vertex_count: verts.len(),
            aux_bone_count,
        });
    }

    let verts = parse_obj_vertices(&content)?;
    let (metrics_mm, detected_up_axis, applied_scale) =
        calibrate_vertices_to_metrics(&verts, opts.up_axis, opts.scale_override)?;

    let body_id = opts
        .body_id
        .as_deref()
        .map(sanitize_body_id)
        .unwrap_or(default_body_id);
    let name = opts.name.clone().unwrap_or(default_name);

    let spec = BodyProfileSpec {
        schema_version: 1,
        body: BodyProfileMeta {
            id: body_id,
            name,
            version: opts.version.clone(),
            description: Some(format!(
                "Auto-calibrated from {} ({} vertices, up={}, scale={})",
                path.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("mesh.obj"),
                verts.len(),
                detected_up_axis,
                applied_scale
            )),
        },
        matcher: BodyProfileMatch::default(),
        metrics_mm,
        weight_morph: WeightMorphSpec::default(),
        aux_bones: BTreeMap::new(),
        sockets: BTreeMap::new(),
        custom_landmarks: BTreeMap::new(),
        soft_tissue_profiles: BTreeMap::new(),
        spring_bones: Vec::new(),
        sdf_overrides: BTreeMap::new(),
        garment_refit: GarmentRefitConfig::default(),
        body_swap: None,
        material_feedback: None,
    };

    Ok(CalibrationSummary {
        spec,
        detected_up_axis,
        applied_scale,
        vertex_count: verts.len(),
        aux_bone_count: 0,
    })
}

fn merge_metrics_overrides(dst: &mut BodyMetricsMmSpec, ov: &BodyMetricsMmSpec) {
    macro_rules! take_some {
        ($field:ident) => {
            if ov.$field.is_some() {
                dst.$field = ov.$field;
            }
        };
    }
    take_some!(pelvis_height_mm);
    take_some!(shoulder_height_mm);
    take_some!(shoulder_width_mm);
    take_some!(arm_span_mm);
    take_some!(upper_leg_mm);
    take_some!(lower_leg_mm);
    take_some!(heel_offset_mm);
    take_some!(chest_anterior_mm);
    take_some!(chest_posterior_mm);
    take_some!(chest_width_mm);
    take_some!(chest_depth_mm);
    take_some!(belly_anterior_mm);
    take_some!(belly_posterior_mm);
    take_some!(waist_width_mm);
    take_some!(belly_depth_mm);
    take_some!(pelvis_anterior_mm);
    take_some!(pelvis_posterior_mm);
    take_some!(hip_width_mm);
    take_some!(pelvis_depth_mm);
    take_some!(arm_radius_mm);
    take_some!(thigh_radius_mm);
    take_some!(limb_radius_mm);
}

/// Build a lint-clean [`BodyProfileSpec`] from resolved studio / runtime skeleton metrics.
pub fn build_body_profile_from_metrics(
    body_id: &str,
    name: &str,
    skel: SkeletonMetrics,
    directional: DirectionalBodyMetricsMm,
    default_refit_mode: GarmentRefitMode,
) -> BodyProfileSpec {
    let metrics_mm = BodyMetricsMmSpec {
        pelvis_height_mm: Some(quantize_mm_5(skel.pelvis_height_mm).clamp(450, 1350)),
        shoulder_height_mm: Some(quantize_mm_5(skel.shoulder_height_mm).clamp(750, 2050)),
        shoulder_width_mm: Some(quantize_mm_5(directional.shoulder_width_mm).clamp(200, 780)),
        arm_span_mm: Some(quantize_mm_5(skel.arm_span_mm).clamp(800, 2400)),
        upper_leg_mm: Some(quantize_mm_5(skel.upper_leg_mm).clamp(200, 700)),
        lower_leg_mm: Some(quantize_mm_5(skel.lower_leg_mm).clamp(200, 700)),
        heel_offset_mm: Some(quantize_mm_5(skel.heel_offset_mm).clamp(0, 180)),
        chest_anterior_mm: Some(quantize_mm_5(directional.chest_anterior_mm).clamp(25, 450)),
        chest_posterior_mm: Some(quantize_mm_5(directional.chest_posterior_mm).clamp(25, 350)),
        chest_width_mm: Some(quantize_mm_5(directional.chest_width_mm).clamp(120, 750)),
        chest_depth_mm: None,
        belly_anterior_mm: Some(quantize_mm_5(directional.belly_anterior_mm).clamp(25, 500)),
        belly_posterior_mm: Some(quantize_mm_5(directional.belly_posterior_mm).clamp(25, 350)),
        waist_width_mm: Some(quantize_mm_5(directional.waist_width_mm).clamp(120, 750)),
        belly_depth_mm: None,
        pelvis_anterior_mm: Some(quantize_mm_5(directional.pelvis_anterior_mm).clamp(25, 400)),
        pelvis_posterior_mm: Some(quantize_mm_5(directional.pelvis_posterior_mm).clamp(25, 450)),
        hip_width_mm: Some(quantize_mm_5(directional.hip_width_mm).clamp(120, 750)),
        pelvis_depth_mm: None,
        arm_radius_mm: Some(quantize_mm_5(directional.arm_radius_mm).clamp(20, 150)),
        thigh_radius_mm: Some(quantize_mm_5(directional.thigh_radius_mm).clamp(30, 200)),
        limb_radius_mm: None,
    };

    BodyProfileSpec {
        schema_version: 1,
        body: BodyProfileMeta {
            id: sanitize_body_id(body_id),
            name: if name.trim().is_empty() {
                "Exported Body Profile".to_string()
            } else {
                name.trim().to_string()
            },
            version: "1.0.0".to_string(),
            description: Some("Exported from Backlot Live Studio".to_string()),
        },
        matcher: BodyProfileMatch::default(),
        metrics_mm,
        weight_morph: WeightMorphSpec::default(),
        aux_bones: BTreeMap::new(),
        sockets: BTreeMap::new(),
        custom_landmarks: BTreeMap::new(),
        soft_tissue_profiles: BTreeMap::new(),
        spring_bones: Vec::new(),
        sdf_overrides: BTreeMap::new(),
        garment_refit: GarmentRefitConfig {
            default_mode: default_refit_mode,
            ..Default::default()
        },
        body_swap: None,
        material_feedback: None,
    }
}

fn toml_quote(s: &str) -> String {
    let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

/// Format a [`BodyProfileSpec`] into a clean, readable, lint-clean `body_profile.toml`.
pub fn render_body_profile_toml(spec: &BodyProfileSpec) -> String {
    let mut lines = Vec::new();
    lines.push("#:schema ../../schemas/body_profile.schema.json".to_string());
    lines.push(format!("schema_version = {}", spec.schema_version));
    lines.push(String::new());
    lines.push("[body]".to_string());
    lines.push(format!("id = {}", toml_quote(&spec.body.id)));
    lines.push(format!("name = {}", toml_quote(&spec.body.name)));
    lines.push(format!("version = {}", toml_quote(&spec.body.version)));
    if let Some(desc) = &spec.body.description {
        lines.push(format!("description = {}", toml_quote(desc)));
    }

    if !spec.matcher.ped_model_hashes.is_empty()
        || !spec.matcher.base_body_upper_hashes.is_empty()
        || !spec.matcher.base_body_lower_hashes.is_empty()
        || !spec.matcher.skeleton_sig_hashes.is_empty()
    {
        lines.push(String::new());
        lines.push("[match]".to_string());
        let fmt_u64_list = |vals: &[u64]| -> String {
            let items: Vec<String> = vals.iter().map(|v| format!("0x{v:08X}")).collect();
            format!("[{}]", items.join(", "))
        };
        if !spec.matcher.ped_model_hashes.is_empty() {
            lines.push(format!(
                "ped_model_hashes = {}",
                fmt_u64_list(&spec.matcher.ped_model_hashes)
            ));
        }
        if !spec.matcher.base_body_upper_hashes.is_empty() {
            lines.push(format!(
                "base_body_upper_hashes = {}",
                fmt_u64_list(&spec.matcher.base_body_upper_hashes)
            ));
        }
        if !spec.matcher.base_body_lower_hashes.is_empty() {
            lines.push(format!(
                "base_body_lower_hashes = {}",
                fmt_u64_list(&spec.matcher.base_body_lower_hashes)
            ));
        }
        if !spec.matcher.skeleton_sig_hashes.is_empty() {
            lines.push(format!(
                "skeleton_sig_hashes = {}",
                fmt_u64_list(&spec.matcher.skeleton_sig_hashes)
            ));
        }
    }

    lines.push(String::new());
    lines.push("[metrics_mm]".to_string());
    let m = &spec.metrics_mm;
    macro_rules! emit_opt_mm {
        ($field:ident) => {
            if let Some(v) = m.$field {
                lines.push(format!("{} = {v}", stringify!($field)));
            }
        };
    }
    emit_opt_mm!(pelvis_height_mm);
    emit_opt_mm!(shoulder_height_mm);
    emit_opt_mm!(shoulder_width_mm);
    emit_opt_mm!(arm_span_mm);
    emit_opt_mm!(upper_leg_mm);
    emit_opt_mm!(lower_leg_mm);
    emit_opt_mm!(heel_offset_mm);
    emit_opt_mm!(chest_anterior_mm);
    emit_opt_mm!(chest_posterior_mm);
    emit_opt_mm!(chest_width_mm);
    emit_opt_mm!(chest_depth_mm);
    emit_opt_mm!(belly_anterior_mm);
    emit_opt_mm!(belly_posterior_mm);
    emit_opt_mm!(waist_width_mm);
    emit_opt_mm!(belly_depth_mm);
    emit_opt_mm!(pelvis_anterior_mm);
    emit_opt_mm!(pelvis_posterior_mm);
    emit_opt_mm!(hip_width_mm);
    emit_opt_mm!(pelvis_depth_mm);
    emit_opt_mm!(arm_radius_mm);
    emit_opt_mm!(thigh_radius_mm);
    emit_opt_mm!(limb_radius_mm);

    if !spec.aux_bones.is_empty() {
        lines.push(String::new());
        lines.push("[aux_bones]".to_string());
        for (role, val) in &spec.aux_bones {
            let key = toml_quote(role);
            match val {
                BoneNameOrList::Single(b) => lines.push(format!("{key} = {}", toml_quote(b))),
                BoneNameOrList::List(list) => {
                    let quoted: Vec<String> = list.iter().map(|s| toml_quote(s)).collect();
                    lines.push(format!("{key} = [{}]", quoted.join(", ")));
                }
            }
        }
    }

    lines.push(String::new());
    lines.push("[garment_refit]".to_string());
    lines.push(format!(
        "default_mode = {}",
        toml_quote(spec.garment_refit.default_mode.as_str())
    ));

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

fn is_valid_semver(raw: &str) -> bool {
    let core = raw.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && !(p.len() > 1 && p.starts_with('0'))
    })
}

fn is_valid_body_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    })
}

fn lint_refit_params(params: &GarmentRefitParams, prefix: &str, issues: &mut Vec<LintIssue>) {
    for (fname, v, lo, hi) in [
        ("radial_scale", params.radial_scale, 0.50_f32, 1.50_f32),
        ("anterior_scale", params.anterior_scale, 0.50, 1.50),
        ("posterior_scale", params.posterior_scale, 0.50, 1.50),
        ("width_scale", params.width_scale, 0.50, 1.50),
        (
            "spring_amplitude_scale",
            params.spring_amplitude_scale,
            0.0,
            2.0,
        ),
        ("spring_damping_mult", params.spring_damping_mult, 0.25, 4.0),
    ] {
        if !v.is_finite() || !(lo..=hi).contains(&v) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{prefix}.{fname}"),
                message: format!("{fname} {v} out of valid range [{lo}, {hi}]"),
                hint: Some(format!("Keep `{fname}` within `{lo}..={hi}`.")),
            });
        }
    }
}

fn lint_relative_bsdf_path(path: &str, field: String, issues: &mut Vec<LintIssue>) {
    let has_drive = path.as_bytes().get(1) == Some(&b':');
    if path.trim().is_empty()
        || path.contains("..")
        || path.starts_with('/')
        || path.starts_with('\\')
        || has_drive
        || !path.ends_with(".bsdf")
    {
        issues.push(LintIssue {
            code: "E0219",
            severity: LintSeverity::Error,
            field,
            message: format!(
                "invalid `.bsdf` path `{path}`: must be a relative `.bsdf` path without `..`"
            ),
            hint: Some("Use a pack-relative path such as `sdfs/chest.bsdf`.".into()),
        });
    }
}

fn lint_profile_socket(name: &str, sock: &SocketSpec, issues: &mut Vec<LintIssue>) {
    let field_prefix = format!("sockets.{name}");
    if sock.parent_bone.trim().is_empty() || sock.parent_bone.chars().any(char::is_whitespace) {
        issues.push(LintIssue {
            code: "E0229",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.parent_bone"),
            message: format!("socket `{name}` has empty or invalid parent_bone"),
            hint: Some("Specify a valid skeleton bone such as `SKEL_Spine3` or `SKEL_Head`.".into()),
        });
    }
    if !sock.offset_local.iter().all(|v| v.is_finite()) {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.offset_local"),
            message: format!("socket `{name}` offset_local must contain finite floats"),
            hint: None,
        });
    }
    if !sock.rotation_deg.iter().all(|v| v.is_finite()) {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: format!("{field_prefix}.rotation_deg"),
            message: format!("socket `{name}` rotation_deg must contain finite floats"),
            hint: None,
        });
    }
    if let Some(part) = sock.proxy_part.as_deref() {
        if part == "*" || !is_valid_contact_part(part) {
            issues.push(LintIssue {
                code: "E0228",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.proxy_part"),
                message: format!("socket `{name}` has invalid proxy_part `{part}`"),
                hint: Some("Use a canonical body-proxy part such as `chest`, `belly`, `pelvis`, or `head`.".into()),
            });
        }
    }
    if let Some(r) = sock.entry_radius_m {
        if !r.is_finite() || r <= 0.0 || r > 0.5 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.entry_radius_m"),
                message: format!("socket `{name}` entry_radius_m {r} out of (0.0, 0.5]"),
                hint: None,
            });
        }
    }
    if let (Some(min_d), Some(max_d)) = (sock.min_depth_m, sock.max_depth_m) {
        if !min_d.is_finite() || !max_d.is_finite() || min_d > max_d {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.max_depth_m"),
                message: format!("socket `{name}` min_depth_m ({min_d}) exceeds max_depth_m ({max_d})"),
                hint: None,
            });
        }
    }
    if sock.kind == SocketKind::Corridor && sock.entry_radius_m.is_none() {
        issues.push(LintIssue {
            code: "W0230",
            severity: LintSeverity::Warning,
            field: format!("{field_prefix}.entry_radius_m"),
            message: format!("corridor socket `{name}` omits `entry_radius_m` (will use default)"),
            hint: Some("Set `entry_radius_m = 0.028` for explicit corridor capture geometry.".into()),
        });
    }
    if let Some(hold_deg) = sock.hold_aim_angle_deg {
        if !hold_deg.is_finite() || !(1.0..=89.0).contains(&hold_deg) {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.hold_aim_angle_deg"),
                message: format!("socket `{name}` hold_aim_angle_deg {hold_deg} out of [1, 89]"),
                hint: None,
            });
        }
    }
    if let Some(bio) = sock.biomechanics {
        for (k, v) in [
            ("firmness", bio.firmness),
            ("friction", bio.friction),
            ("responsiveness", bio.responsiveness),
        ] {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("{field_prefix}.biomechanics.{k}"),
                    message: format!("socket `{name}` biomechanics.{k} {v} out of [0, 1]"),
                    hint: None,
                });
            }
        }
    }
    for (k, opt) in [
        ("stroke_drag", sock.stroke_drag),
        ("stroke_follow_through", sock.stroke_follow_through),
    ] {
        if let Some(v) = opt {
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("{field_prefix}.{k}"),
                    message: format!("socket `{name}` {k} {v} out of [0, 1]"),
                    hint: None,
                });
            }
        }
    }
    for (w_idx, wp) in sock.depth_waypoints.iter().enumerate() {
        if !wp.depth_m.is_finite()
            || wp.depth_m < 0.0
            || !wp.offset_local.iter().all(|v| v.is_finite())
        {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("{field_prefix}.depth_waypoints[{w_idx}]"),
                message: format!("socket `{name}` depth_waypoint[{w_idx}] must have finite depth_m >= 0 and finite offset_local"),
                hint: None,
            });
        }
    }
    if let Some(sdf) = sock.sdf_path.as_deref() {
        lint_relative_bsdf_path(sdf, format!("{field_prefix}.sdf_path"), issues);
    }
}

/// Validate a standalone `body_profile.toml` specification (`[body]`, `[metrics_mm]` physiological
/// bounds, `[weight_morph]` ranges, `[garment_refit]` modes, `[aux_bones]`, `[sockets.*]`, and
/// `[[spring_bones]]`).
pub fn lint_body_profile_spec(spec: &BodyProfileSpec) -> Vec<LintIssue> {
    let mut issues = Vec::new();

    if spec.body.id.trim().is_empty() {
        issues.push(LintIssue {
            code: "E0201",
            severity: LintSeverity::Error,
            field: "body.id".into(),
            message: "body_profile `[body].id` must not be empty".into(),
            hint: Some("Use dot-namespaced lowercase ASCII such as `acme.athletic-v1`.".into()),
        });
    } else if !is_valid_body_id(&spec.body.id) {
        issues.push(LintIssue {
            code: "E0201",
            severity: LintSeverity::Error,
            field: "body.id".into(),
            message: format!("invalid body_profile id `{}`", spec.body.id),
            hint: Some("Use dot-namespaced lowercase ASCII such as `acme.athletic-v1`.".into()),
        });
    }

    if spec.body.name.trim().is_empty() {
        issues.push(LintIssue {
            code: "E0201",
            severity: LintSeverity::Error,
            field: "body.name".into(),
            message: "body_profile `[body].name` must not be empty".into(),
            hint: None,
        });
    }

    if !is_valid_semver(&spec.body.version) {
        issues.push(LintIssue {
            code: "E0202",
            severity: LintSeverity::Error,
            field: "body.version".into(),
            message: format!("invalid body_profile SemVer version `{}`", spec.body.version),
            hint: Some("Use strict SemVer 2.0.0 such as `1.0.0`.".into()),
        });
    }

    // Physiological bounds on [metrics_mm].
    let m = &spec.metrics_mm;
    let mm_checks: &[(&str, Option<u16>, u16, u16)] = &[
        ("pelvis_height_mm", m.pelvis_height_mm, 400, 1400),
        ("shoulder_height_mm", m.shoulder_height_mm, 700, 2100),
        ("shoulder_width_mm", m.shoulder_width_mm, 200, 800),
        ("arm_span_mm", m.arm_span_mm, 700, 2500),
        ("upper_leg_mm", m.upper_leg_mm, 150, 750),
        ("lower_leg_mm", m.lower_leg_mm, 150, 750),
        ("heel_offset_mm", m.heel_offset_mm, 0, 200),
        ("chest_anterior_mm", m.chest_anterior_mm, 20, 500),
        ("chest_posterior_mm", m.chest_posterior_mm, 20, 400),
        ("chest_width_mm", m.chest_width_mm, 120, 750),
        ("chest_depth_mm", m.chest_depth_mm, 50, 800),
        ("belly_anterior_mm", m.belly_anterior_mm, 20, 500),
        ("belly_posterior_mm", m.belly_posterior_mm, 20, 400),
        ("waist_width_mm", m.waist_width_mm, 120, 750),
        ("belly_depth_mm", m.belly_depth_mm, 50, 800),
        ("pelvis_anterior_mm", m.pelvis_anterior_mm, 20, 450),
        ("pelvis_posterior_mm", m.pelvis_posterior_mm, 20, 450),
        ("hip_width_mm", m.hip_width_mm, 120, 750),
        ("pelvis_depth_mm", m.pelvis_depth_mm, 50, 800),
        ("arm_radius_mm", m.arm_radius_mm, 18, 160),
        ("thigh_radius_mm", m.thigh_radius_mm, 28, 220),
        ("limb_radius_mm", m.limb_radius_mm, 18, 200),
    ];
    for &(field_name, opt_val, lo, hi) in mm_checks {
        if let Some(v) = opt_val {
            if !(lo..=hi).contains(&v) {
                issues.push(LintIssue {
                    code: "E0240",
                    severity: LintSeverity::Error,
                    field: format!("metrics_mm.{field_name}"),
                    message: format!(
                        "{field_name} = {v} mm is outside physiological bounds [{lo}, {hi}] mm"
                    ),
                    hint: Some(format!("Verify mesh scale (meters vs cm) and keep `{field_name}` within `{lo}..={hi}` mm.")),
                });
            }
        }
    }
    if let (Some(pel), Some(sh)) = (m.pelvis_height_mm, m.shoulder_height_mm) {
        if sh <= pel {
            issues.push(LintIssue {
                code: "E0240",
                severity: LintSeverity::Error,
                field: "metrics_mm.shoulder_height_mm".into(),
                message: format!(
                    "shoulder_height_mm ({sh} mm) must exceed pelvis_height_mm ({pel} mm)"
                ),
                hint: Some("Check up-axis orientation (`--up-axis y` vs `--up-axis z`).".into()),
            });
        }
    }

    // [weight_morph] finite & physiological delta bounds.
    let wm = &spec.weight_morph;
    if !wm.muscular_factor.is_finite() || !(0.0..=1.0).contains(&wm.muscular_factor) {
        issues.push(LintIssue {
            code: "E0209",
            severity: LintSeverity::Error,
            field: "weight_morph.muscular_factor".into(),
            message: format!(
                "weight_morph.muscular_factor {} out of [0.0, 1.0]",
                wm.muscular_factor
            ),
            hint: None,
        });
    }
    for (bucket, delta) in [
        ("skinny", &wm.skinny),
        ("heavy", &wm.heavy),
        ("muscular", &wm.muscular),
    ] {
        let vals = [
            ("chest_anterior_mm", delta.chest_anterior_mm),
            ("chest_posterior_mm", delta.chest_posterior_mm),
            ("chest_width_mm", delta.chest_width_mm),
            ("belly_anterior_mm", delta.belly_anterior_mm),
            ("belly_posterior_mm", delta.belly_posterior_mm),
            ("waist_width_mm", delta.waist_width_mm),
            ("pelvis_anterior_mm", delta.pelvis_anterior_mm),
            ("pelvis_posterior_mm", delta.pelvis_posterior_mm),
            ("hip_width_mm", delta.hip_width_mm),
            ("shoulder_width_mm", delta.shoulder_width_mm),
            ("arm_radius_mm", delta.arm_radius_mm),
            ("thigh_radius_mm", delta.thigh_radius_mm),
        ];
        for (k, v) in vals {
            if !v.is_finite() || !(-250.0..=300.0).contains(&v) {
                issues.push(LintIssue {
                    code: "E0209",
                    severity: LintSeverity::Error,
                    field: format!("weight_morph.{bucket}.{k}"),
                    message: format!(
                        "weight_morph.{bucket}.{k} = {v} mm is out of [-250, 300] mm"
                    ),
                    hint: None,
                });
            }
        }
    }

    // [garment_refit] parameter ranges.
    for (mode_name, opt) in [
        ("natural", &spec.garment_refit.natural),
        ("compressed", &spec.garment_refit.compressed),
        ("squished", &spec.garment_refit.squished),
        ("rigid_armor", &spec.garment_refit.rigid_armor),
    ] {
        if let Some(params) = opt {
            lint_refit_params(params, &format!("garment_refit.{mode_name}"), &mut issues);
        }
    }

    // [aux_bones]
    for (role, target) in &spec.aux_bones {
        if !role.starts_with("@role:aux.") {
            issues.push(LintIssue {
                code: "W0241",
                severity: LintSeverity::Warning,
                field: format!("aux_bones.{role}"),
                message: format!(
                    "aux_bones key `{role}` does not use canonical `@role:aux.*` prefix"
                ),
                hint: Some("Use canonical keys such as `@role:aux.chest_l`, `@role:aux.glute_r`, or `@role:aux.tail_chain`.".into()),
            });
        }
        let bone_vec = target.to_vec();
        if bone_vec.is_empty() || bone_vec.iter().any(|b| b.trim().is_empty()) {
            issues.push(LintIssue {
                code: "E0241",
                severity: LintSeverity::Error,
                field: format!("aux_bones.{role}"),
                message: format!("aux_bones entry `{role}` contains an empty bone name"),
                hint: None,
            });
        }
    }

    // [sdf_overrides]
    for (k, p) in &spec.sdf_overrides {
        lint_relative_bsdf_path(p, format!("sdf_overrides.{k}"), &mut issues);
    }

    // [sockets.*]
    for (sname, sock) in &spec.sockets {
        lint_profile_socket(sname, sock, &mut issues);
    }

    // [[spring_bones]]
    for (idx, sb) in spec.spring_bones.iter().enumerate() {
        if sb.id.trim().is_empty() || sb.bone.trim().is_empty() {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{idx}]"),
                message: "spring_bone requires non-empty `id` and `bone`".into(),
                hint: None,
            });
        }
        if !sb.freq_hz.is_finite() || sb.freq_hz <= 0.0 || !sb.damping.is_finite() || sb.damping <= 0.0 {
            issues.push(LintIssue {
                code: "E0209",
                severity: LintSeverity::Error,
                field: format!("spring_bones[{idx}]"),
                message: format!(
                    "spring_bone `{}` requires finite freq_hz > 0 and damping > 0",
                    sb.id
                ),
                hint: None,
            });
        }
    }

    issues
}

/// Detect whether `path` targets a standalone `body_profile.toml` file.
pub fn is_body_profile_filename(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with("body_profile.toml"))
}

/// Lint a standalone `body_profile.toml` file for `backlot-cli lint`.
pub fn cmd_lint_body_profile(path: &Path, content: &str, format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("lint");
    let path_str = path.display().to_string();

    let spec = match parse_body_profile_toml(content) {
        Ok(s) => s,
        Err(e) => {
            let span = toml::from_str::<toml::Value>(content)
                .err()
                .and_then(|te| te.span())
                .and_then(|s| {
                    extract_source_span_from_offset(
                        content,
                        s.start,
                        s.end.saturating_sub(s.start).max(1),
                    )
                });
            report.push_with_span(
                Diagnostic {
                    code: "E0200".into(),
                    severity: Severity::Error,
                    path: Some(path_str),
                    field: None,
                    message: e.to_string(),
                    hint: Some(
                        "Ensure valid TOML matching `schemas/body_profile.schema.json` with `schema_version = 1`."
                            .into(),
                    ),
                },
                span,
            );
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let issues = lint_body_profile_spec(&spec);
    if issues.is_empty() {
        report.push(Diagnostic {
            code: "I0240".into(),
            severity: Severity::Info,
            path: Some(path_str),
            field: None,
            message: format!(
                "body_profile `{}@{}` passed linting ({} aux_bone(s), {} socket(s), {} spring_bone(s))",
                spec.body.id,
                spec.body.version,
                spec.aux_bones.len(),
                spec.sockets.len(),
                spec.spring_bones.len()
            ),
            hint: None,
        });
    } else {
        for issue in issues {
            let span = find_source_span_for_needle(content, &issue.field);
            report.push_with_span(
                Diagnostic {
                    code: issue.code.into(),
                    severity: match issue.severity {
                        LintSeverity::Error => Severity::Error,
                        LintSeverity::Warning => Severity::Warning,
                    },
                    path: Some(path_str.clone()),
                    field: Some(issue.field),
                    message: issue.message,
                    hint: issue.hint,
                },
                span,
            );
        }
    }

    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// CLI entrypoint for `backlot-cli calibrate-mesh <mesh.obj|bounds.json> ...`.
#[allow(clippy::too_many_arguments)]
pub fn cmd_calibrate_mesh(
    input: &Path,
    body_id: Option<&str>,
    name: Option<&str>,
    version: &str,
    up_axis_raw: &str,
    scale: Option<f32>,
    out_path: Option<&Path>,
    format: OutputFormat,
) -> ExitCode {
    let mut report = DiagnosticReport::new("calibrate-mesh");
    let Some(up_axis) = UpAxisMode::parse(up_axis_raw) else {
        report.push(Diagnostic {
            code: "E0970".into(),
            severity: Severity::Error,
            path: Some(input.display().to_string()),
            field: Some("--up-axis".into()),
            message: format!("invalid --up-axis `{up_axis_raw}` (expected `auto`, `y`, or `z`)"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    };

    let opts = CalibrateOptions {
        body_id: body_id.map(str::to_string),
        name: name.map(str::to_string),
        version: version.to_string(),
        up_axis,
        scale_override: scale,
    };

    let summary = match calibrate_file(input, &opts) {
        Ok(s) => s,
        Err(err) => {
            report.push(Diagnostic {
                code: "E0971".into(),
                severity: Severity::Error,
                path: Some(input.display().to_string()),
                field: None,
                message: err,
                hint: Some(
                    "Pass a Wavefront `.obj` mesh (`v x y z` vertices) or a JSON skeleton/bounds dump."
                        .into(),
                ),
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    };

    let toml_out = render_body_profile_toml(&summary.spec);
    // Self-verify round-trip parse & lint before emitting.
    match parse_body_profile_toml(&toml_out) {
        Ok(parsed) => {
            let lint_issues = lint_body_profile_spec(&parsed);
            if lint_issues
                .iter()
                .any(|i| i.severity == LintSeverity::Error)
            {
                for issue in lint_issues {
                    report.push(Diagnostic {
                        code: issue.code.into(),
                        severity: match issue.severity {
                            LintSeverity::Error => Severity::Error,
                            LintSeverity::Warning => Severity::Warning,
                        },
                        path: Some(input.display().to_string()),
                        field: Some(issue.field),
                        message: issue.message,
                        hint: issue.hint,
                    });
                }
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            }
        }
        Err(e) => {
            report.push(Diagnostic {
                code: "E0972".into(),
                severity: Severity::Error,
                path: Some(input.display().to_string()),
                field: None,
                message: format!("internal error: generated TOML failed schema validation: {e}"),
                hint: None,
            });
            println!("{}", report.render(format));
            return ExitCode::FAILURE;
        }
    }

    let resolved_out: PathBuf = match out_path {
        Some(p) => p.to_path_buf(),
        None => input
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("body_profile.toml"),
    };

    if let Err(e) = write_file_atomic(&resolved_out, toml_out.as_bytes()) {
        report.push(Diagnostic {
            code: "E0973".into(),
            severity: Severity::Error,
            path: Some(resolved_out.display().to_string()),
            field: None,
            message: format!("failed to write body_profile.toml: {e}"),
            hint: None,
        });
        println!("{}", report.render(format));
        return ExitCode::FAILURE;
    }

    let m = &summary.spec.metrics_mm;
    report.push(Diagnostic {
        code: "I0970".into(),
        severity: Severity::Info,
        path: Some(resolved_out.display().to_string()),
        field: Some(summary.spec.body.id.clone()),
        message: format!(
            "calibrated `{}` ({} verts, up={}, scale={:.4}, aux_bones={}) -> chest={}/{}/{}mm belly={}/{}/{}mm pelvis={}/{}/{}mm arm={}mm thigh={}mm",
            summary.spec.body.id,
            summary.vertex_count,
            summary.detected_up_axis,
            summary.applied_scale,
            summary.aux_bone_count,
            m.chest_anterior_mm.unwrap_or(0),
            m.chest_posterior_mm.unwrap_or(0),
            m.chest_width_mm.unwrap_or(0),
            m.belly_anterior_mm.unwrap_or(0),
            m.belly_posterior_mm.unwrap_or(0),
            m.waist_width_mm.unwrap_or(0),
            m.pelvis_anterior_mm.unwrap_or(0),
            m.pelvis_posterior_mm.unwrap_or(0),
            m.hip_width_mm.unwrap_or(0),
            m.arm_radius_mm.unwrap_or(0),
            m.thigh_radius_mm.unwrap_or(0),
        ),
        hint: Some(format!(
            "Verify with `backlot-cli lint {}`.",
            resolved_out.display()
        )),
    });
    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Synthesize a realistic asymmetric humanoid OBJ in Y-up centimeters (176 cm tall,
    /// protruding anterior chest = 175 mm vs posterior = 105 mm, full hips = 380 mm, T-pose arms & thighs).
    fn make_synthetic_yup_cm_obj() -> String {
        let mut out = String::from("# Synthetic asymmetric Y-up cm humanoid mesh\n");
        let push_ellipsoid = |buf: &mut String,
                              cx_m: f32,
                              cz_m: f32,
                              rx_m: f32,
                              ant_m: f32,
                              post_m: f32,
                              rz_m: f32| {
            // Sample rings in canonical Z-up meters, then convert to Y-up cm:
            // canonical (x, y, z) where -Y is forward, +Z is up -> Y-up OBJ (x, z, -y) * 100.
            for iz in -4..=4 {
                let nz = iz as f32 / 4.5;
                let r_ring = (1.0 - nz * nz).max(0.05).sqrt();
                let z = cz_m + nz * rz_m;
                for ia in 0..24 {
                    let ang = (ia as f32 / 24.0) * std::f32::consts::TAU;
                    let ux = ang.cos();
                    let uy = ang.sin();
                    let x = cx_m + ux * rx_m * r_ring;
                    let y = if uy < 0.0 {
                        uy * ant_m * r_ring
                    } else {
                        uy * post_m * r_ring
                    };
                    // Convert canonical (x, y, z) -> Y-up cm: (x*100, z*100, -y*100).
                    buf.push_str(&format!(
                        "v {:.4} {:.4} {:.4}\n",
                        x * 100.0,
                        z * 100.0,
                        -y * 100.0
                    ));
                }
            }
        };

        // Feet at z=0.0, head top at z=1.76m.
        push_ellipsoid(&mut out, 0.0, 0.02, 0.12, 0.12, 0.08, 0.02);
        push_ellipsoid(&mut out, 0.0, 1.66, 0.085, 0.10, 0.10, 0.10);
        // Pelvis (z~0.90m): anterior 110mm, posterior 155mm, half-width 190mm (380mm hips)
        push_ellipsoid(&mut out, 0.0, 0.90, 0.19, 0.11, 0.155, 0.11);
        // Belly/Waist (z~1.08m): anterior 125mm, posterior 100mm, half-width 150mm (300mm waist)
        push_ellipsoid(&mut out, 0.0, 1.08, 0.15, 0.125, 0.10, 0.11);
        // Chest (z~1.29m): anterior 175mm, posterior 105mm, half-width 180mm (360mm chest)
        push_ellipsoid(&mut out, 0.0, 1.29, 0.18, 0.175, 0.105, 0.12);
        // Shoulders + T-pose arms (radius 50mm)
        for &sx in &[-1.0_f32, 1.0_f32] {
            for step in 0..8 {
                let x = sx * (0.24 + step as f32 * 0.08);
                push_ellipsoid(&mut out, x, 1.40, 0.04, 0.05, 0.05, 0.05);
            }
        }
        // Left & right thighs (z~0.65m, radius 85mm)
        for &sx in &[-0.10_f32, 0.10_f32] {
            push_ellipsoid(&mut out, sx, 0.65, 0.085, 0.085, 0.085, 0.18);
        }
        out
    }

    #[test]
    fn calibrate_obj_yup_cm_preserves_asymmetry_and_passes_lint() {
        let dir = std::env::temp_dir().join(format!("backlot_cal_obj_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let obj_path = dir.join("athletic_body.obj");
        let out_path = dir.join("body_profile.toml");
        fs::write(&obj_path, make_synthetic_yup_cm_obj()).unwrap();

        let code = cmd_calibrate_mesh(
            &obj_path,
            Some("acme.athletic-v1"),
            Some("Acme Athletic"),
            "1.0.0",
            "auto",
            None,
            Some(&out_path),
            OutputFormat::Json,
        );
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(out_path.is_file());

        let raw = fs::read_to_string(&out_path).unwrap();
        let parsed = parse_body_profile_toml(&raw).expect("valid BodyProfileSpec TOML");
        assert_eq!(parsed.body.id, "acme.athletic-v1");
        assert_eq!(parsed.body.name, "Acme Athletic");
        let m = parsed.metrics_mm;
        // Anterior chest (~175mm) must clearly exceed posterior chest (~105mm).
        assert!(
            m.chest_anterior_mm.unwrap() > m.chest_posterior_mm.unwrap() + 40,
            "expected asymmetric chest anterior > posterior, got {m:?}"
        );
        // Posterior pelvis (~155mm) must exceed anterior pelvis (~110mm).
        assert!(
            m.pelvis_posterior_mm.unwrap() > m.pelvis_anterior_mm.unwrap() + 20,
            "expected asymmetric pelvis posterior > anterior, got {m:?}"
        );
        assert!((40..=70).contains(&m.arm_radius_mm.unwrap()));
        assert!((70..=105).contains(&m.thigh_radius_mm.unwrap()));

        let issues = lint_body_profile_spec(&parsed);
        assert!(issues.is_empty(), "generated body_profile must lint clean: {issues:?}");

        assert_eq!(
            cmd_lint_body_profile(&out_path, &raw, OutputFormat::Json),
            ExitCode::SUCCESS
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn calibrate_json_skeleton_populates_aux_bones_and_linter_flags_invalid_profiles() {
        let dir = std::env::temp_dir().join(format!("backlot_cal_json_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let json_path = dir.join("custom_rig_bounds.json");
        fs::write(
            &json_path,
            r#"{
  "body_id": "acme.custom-rig",
  "name": "Custom Aux Rig",
  "bones": [
    "SKEL_Pelvis",
    "SKEL_Spine3",
    "L_Breast",
    "R_Breast",
    "Glute_L",
    "Glute_R",
    "Tail_01",
    "Tail_02"
  ],
  "metrics_mm": {
    "chest_anterior_mm": 185,
    "chest_posterior_mm": 100,
    "pelvis_posterior_mm": 165
  }
}"#,
        )
        .unwrap();

        let summary = calibrate_file(&json_path, &CalibrateOptions::default()).unwrap();
        assert_eq!(
            summary.spec.aux_bones.get("@role:aux.chest_l"),
            Some(&BoneNameOrList::Single("L_Breast".into()))
        );
        assert_eq!(
            summary.spec.aux_bones.get("@role:aux.chest_r"),
            Some(&BoneNameOrList::Single("R_Breast".into()))
        );
        assert_eq!(
            summary.spec.aux_bones.get("@role:aux.glute_l"),
            Some(&BoneNameOrList::Single("Glute_L".into()))
        );
        assert_eq!(
            summary.spec.aux_bones.get("@role:aux.tail_chain"),
            Some(&BoneNameOrList::List(vec!["Tail_01".into(), "Tail_02".into()]))
        );
        assert_eq!(summary.spec.metrics_mm.chest_anterior_mm, Some(185));

        let toml_out = render_body_profile_toml(&summary.spec);
        let parsed = parse_body_profile_toml(&toml_out).unwrap();
        assert!(lint_body_profile_spec(&parsed).is_empty());

        // Broken profile: invalid SemVer, out-of-range metric, invalid weight_morph & refit scale, bad socket.
        let bad_toml = r#"
schema_version = 1

[body]
id = "bad_id_no_dot"
name = ""
version = "not-semver"

[metrics_mm]
pelvis_height_mm = 1300
shoulder_height_mm = 1100
chest_anterior_mm = 900

[weight_morph]
muscular_factor = 1.8

[garment_refit.compressed]
radial_scale = 2.5

[sockets.bad_corridor]
parent_bone = "SKEL_Head"
kind = "corridor"
entry_radius_m = -0.1
min_depth_m = 0.2
max_depth_m = 0.1
sdf_path = "../escape.bsdf"
"#;
        let bad_spec = parse_body_profile_toml(bad_toml).unwrap();
        let bad_issues = lint_body_profile_spec(&bad_spec);
        assert!(bad_issues.iter().any(|i| i.field == "body.id"));
        assert!(bad_issues.iter().any(|i| i.field == "body.name"));
        assert!(bad_issues.iter().any(|i| i.field == "body.version"));
        assert!(bad_issues.iter().any(|i| i.field == "metrics_mm.chest_anterior_mm"));
        assert!(bad_issues.iter().any(|i| i.field == "metrics_mm.shoulder_height_mm"));
        assert!(bad_issues.iter().any(|i| i.field == "weight_morph.muscular_factor"));
        assert!(bad_issues.iter().any(|i| i.field == "garment_refit.compressed.radial_scale"));
        assert!(bad_issues.iter().any(|i| i.field == "sockets.bad_corridor.entry_radius_m"));
        assert!(bad_issues.iter().any(|i| i.field == "sockets.bad_corridor.max_depth_m"));
        assert!(bad_issues.iter().any(|i| i.field == "sockets.bad_corridor.sdf_path"));

        let _ = fs::remove_dir_all(&dir);
    }
}
