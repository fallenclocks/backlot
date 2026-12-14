mod collect;
mod strict;

use std::{fs, path::Path, process::ExitCode};

use serde_json::Value;

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

/// Epic #17 hard pass/fail thresholds for live visual & geometric QA reports.
pub const MAX_PROP_TIP_TO_MOUTH_ERROR_MM: f64 = 15.0;
pub const MAX_PROP_TIP_TO_MOUTH_P95_MM: f64 = 20.0;
pub const MAX_PROP_TIP_TO_MOUTH_MAX_MM: f64 = 25.0;
pub const MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM: f64 = 10.0;
pub const MIN_ACTIVE_CURLED_FINGERS: u64 = 10;
pub const MAX_TERRAIN_CLEARANCE_ERROR_MM: f64 = 15.0;
pub const MAX_ELBOW_TWIST_DEG: f64 = 35.0;
pub const MAX_ELBOW_TWIST_NON_HELPER_DEG: f64 = 80.0;

fn lookup_field<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    root.get("metrics")
        .and_then(|m| m.get(key))
        .or_else(|| root.get(key))
}

fn lookup_non_null<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    lookup_field(root, key).filter(|v| !v.is_null())
}

fn parse_finite_f64_value(val: &Value, key: &str) -> Result<f64, String> {
    let Some(n) = val.as_f64() else {
        return Err(format!(
            "metric `{key}` must be a finite number (got {val})"
        ));
    };
    if !n.is_finite() {
        return Err(format!("metric `{key}` is non-finite ({n})"));
    }
    Ok(n)
}

fn parse_u64_value(val: &Value, key: &str) -> Result<u64, String> {
    if let Some(u) = val.as_u64() {
        return Ok(u);
    }
    if let Some(i) = val.as_i64() {
        if i >= 0 {
            return Ok(i as u64);
        }
    }
    Err(format!(
        "metric `{key}` must be a non-negative integer (got {val})"
    ))
}

fn require_finite_f64(root: &Value, key: &str) -> Result<f64, String> {
    let Some(val) = lookup_field(root, key) else {
        return Err(format!("missing required metric `{key}`"));
    };
    parse_finite_f64_value(val, key)
}

fn require_u64(root: &Value, key: &str) -> Result<u64, String> {
    let Some(val) = lookup_field(root, key) else {
        return Err(format!("missing required metric `{key}`"));
    };
    parse_u64_value(val, key)
}

fn compute_probe_sample_stats(root: &Value) -> Option<(usize, f64, f64, f64)> {
    let arr = root.get("probe_samples")?.as_array()?;
    let ok_samples: Vec<&Value> = arr
        .iter()
        .filter(|s| {
            s.get("ok").and_then(|v| v.as_bool()) == Some(true)
                && s.get("prop_tip_to_mouth_error_mm")
                    .and_then(|v| v.as_f64())
                    .is_some_and(f64::is_finite)
        })
        .collect();
    if ok_samples.is_empty() {
        return None;
    }
    let contact_samples: Vec<&Value> = ok_samples
        .iter()
        .copied()
        .filter(|s| {
            s.get("prop_axial_depth_mm")
                .and_then(|v| v.as_f64())
                .is_some_and(|d| d.is_finite() && d >= -5.0)
        })
        .collect();
    let active = if contact_samples.is_empty() {
        &ok_samples
    } else {
        &contact_samples
    };
    let mut errs: Vec<f64> = active
        .iter()
        .filter_map(|s| {
            s.get("prop_tip_to_mouth_error_mm")
                .and_then(|v| v.as_f64())
                .filter(|v| v.is_finite())
        })
        .collect();
    if errs.is_empty() {
        return None;
    }
    errs.sort_by(f64::total_cmp);
    let n = errs.len();
    let mean = errs.iter().sum::<f64>() / n as f64;
    let p95_idx = ((0.95 * n as f64).ceil() as usize)
        .saturating_sub(1)
        .min(n - 1);
    let p95 = errs[p95_idx];
    let max = errs[n - 1];
    Some((n, mean, p95, max))
}

fn elbow_twist_limit_deg(root: &Value) -> f64 {
    let explicit_flag = lookup_non_null(root, "has_forearm_roll_helper")
        .or_else(|| {
            root.get("skeleton_player")
                .and_then(|s| s.get("has_forearm_roll_helper"))
        })
        .and_then(|v| v.as_bool());
    if explicit_flag == Some(false) {
        return MAX_ELBOW_TWIST_NON_HELPER_DEG;
    }
    MAX_ELBOW_TWIST_DEG
}

fn is_forbidden_facial_binding(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("eye")
        || lower.contains("brow")
        || lower.contains("lid")
        || lower.ends_with("skin")
        || lower.contains("skin")
}

fn collect_facial_role_names(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::String(s) => out.push(s.clone()),
        Value::Array(arr) => {
            for item in arr {
                collect_facial_role_names(item, out);
            }
        }
        Value::Object(map) => {
            for v in map.values() {
                collect_facial_role_names(v, out);
            }
        }
        _ => {}
    }
}

fn scan_forbidden_facial_roles(root: &Value) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(v) = root
        .get("skeleton_target")
        .and_then(|s| s.get("facial_roles"))
    {
        collect_facial_role_names(v, &mut names);
    }
    if let Some(v) = root.get("facial_roles") {
        collect_facial_role_names(v, &mut names);
    }
    if let Some(v) = root.get("metrics").and_then(|m| m.get("facial_roles")) {
        collect_facial_role_names(v, &mut names);
    }
    names
        .into_iter()
        .filter(|n| is_forbidden_facial_binding(n))
        .collect()
}

fn count_trace_seh_faults(root: &Value) -> u64 {
    let Some(trace) = root.get("native_trace") else {
        return 0;
    };
    let entries = trace
        .as_array()
        .or_else(|| trace.get("entries").and_then(|e| e.as_array()));
    let Some(entries) = entries else {
        return 0;
    };
    entries
        .iter()
        .filter(|e| {
            e.get("seh_fault")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                || e.get("fault").and_then(|v| v.as_bool()).unwrap_or(false)
        })
        .count() as u64
}

/// Evaluate a parsed live QA report JSON value against all Epic #17 hard pass/fail gates.
pub fn evaluate_live_report_value(root: &Value, path_label: Option<&str>) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("qa evaluate-live-report");
    let path = path_label.map(str::to_string);

    let mut passed_gates = 0u32;
    let mut total_gates = 8u32;

    // 1. prop_tip_to_mouth_error_mm < 15.0 AND multi-sample mean < 15.0, p95 < 20.0, max < 25.0
    let sample_stats = compute_probe_sample_stats(root);
    let explicit_mean = lookup_non_null(root, "prop_tip_to_mouth_mean_mm")
        .map(|v| parse_finite_f64_value(v, "prop_tip_to_mouth_mean_mm"));
    let explicit_p95 = lookup_non_null(root, "prop_tip_to_mouth_p95_mm")
        .map(|v| parse_finite_f64_value(v, "prop_tip_to_mouth_p95_mm"));
    let explicit_max = lookup_non_null(root, "prop_tip_to_mouth_max_mm")
        .map(|v| parse_finite_f64_value(v, "prop_tip_to_mouth_max_mm"));

    match require_finite_f64(root, "prop_tip_to_mouth_error_mm") {
        Ok(v) => {
            let mut fail_reasons = Vec::new();
            if !(0.0..MAX_PROP_TIP_TO_MOUTH_ERROR_MM).contains(&v) {
                fail_reasons.push(format!(
                    "prop_tip_to_mouth_error_mm = {v:.2} mm (must be in [0, {MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1}) mm)"
                ));
            }
            if let Some(res) = explicit_mean {
                match res {
                    Ok(m) if (0.0..MAX_PROP_TIP_TO_MOUTH_ERROR_MM).contains(&m) => {}
                    Ok(m) => fail_reasons.push(format!(
                        "prop_tip_to_mouth_mean_mm = {m:.2} mm (>= {MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1} mm)"
                    )),
                    Err(e) => fail_reasons.push(e),
                }
            }
            if let Some(res) = explicit_p95 {
                match res {
                    Ok(p) if (0.0..MAX_PROP_TIP_TO_MOUTH_P95_MM).contains(&p) => {}
                    Ok(p) => fail_reasons.push(format!(
                        "prop_tip_to_mouth_p95_mm = {p:.2} mm (>= {MAX_PROP_TIP_TO_MOUTH_P95_MM:.1} mm)"
                    )),
                    Err(e) => fail_reasons.push(e),
                }
            }
            if let Some(res) = explicit_max {
                match res {
                    Ok(mx) if (0.0..MAX_PROP_TIP_TO_MOUTH_MAX_MM).contains(&mx) => {}
                    Ok(mx) => fail_reasons.push(format!(
                        "prop_tip_to_mouth_max_mm = {mx:.2} mm (>= {MAX_PROP_TIP_TO_MOUTH_MAX_MM:.1} mm)"
                    )),
                    Err(e) => fail_reasons.push(e),
                }
            }
            if let Some((n, s_mean, s_p95, s_max)) = sample_stats {
                if s_mean >= MAX_PROP_TIP_TO_MOUTH_ERROR_MM
                    || s_p95 >= MAX_PROP_TIP_TO_MOUTH_P95_MM
                    || s_max >= MAX_PROP_TIP_TO_MOUTH_MAX_MM
                {
                    fail_reasons.push(format!(
                        "probe_samples ({n} contact samples): mean={s_mean:.2}mm (<{MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1}), p95={s_p95:.2}mm (<{MAX_PROP_TIP_TO_MOUTH_P95_MM:.1}), max={s_max:.2}mm (<{MAX_PROP_TIP_TO_MOUTH_MAX_MM:.1})"
                    ));
                }
            }

            if fail_reasons.is_empty() {
                passed_gates += 1;
                let detail = if let Some((n, s_mean, s_p95, s_max)) = sample_stats {
                    format!(
                        "PASS: prop_tip_to_mouth_error_mm = {v:.2} mm (n={n}, mean={s_mean:.2}, p95={s_p95:.2}, max={s_max:.2} mm)"
                    )
                } else {
                    format!(
                        "PASS: prop_tip_to_mouth_error_mm = {v:.2} mm (< {MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1} mm)"
                    )
                };
                report.push(Diagnostic {
                    code: "I1201".into(),
                    severity: Severity::Info,
                    path: path.clone(),
                    field: Some("prop_tip_to_mouth_error_mm".into()),
                    message: detail,
                    hint: None,
                });
            } else {
                report.push(Diagnostic {
                    code: "E1201".into(),
                    severity: Severity::Error,
                    path: path.clone(),
                    field: Some("prop_tip_to_mouth_error_mm".into()),
                    message: format!("FAIL: {}", fail_reasons.join("; ")),
                    hint: Some("Check live mouth landmark resolution, multi-sample corridor tracking, and hand/arm IK alignment.".into()),
                });
            }
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1201".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("prop_tip_to_mouth_error_mm".into()),
                message: format!("FAIL: {err}"),
                hint: Some(
                    "Emit finite `prop_tip_to_mouth_error_mm` in the live QA report.".into(),
                ),
            });
        }
    }

    // 2. prop_grip_to_ph_hand_error_mm < 10.0
    match require_finite_f64(root, "prop_grip_to_ph_hand_error_mm") {
        Ok(v) if (0.0..MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM).contains(&v) => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1202".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("prop_grip_to_ph_hand_error_mm".into()),
                message: format!(
                    "PASS: prop_grip_to_ph_hand_error_mm = {v:.2} mm (< {MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM:.1} mm)"
                ),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1202".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("prop_grip_to_ph_hand_error_mm".into()),
                message: format!(
                    "FAIL: prop_grip_to_ph_hand_error_mm = {v:.2} mm (must be in [0, {MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM:.1}) mm)"
                ),
                hint: Some("Verify prop attachment offset against live PH_R_Hand / hand.prop_socket_r.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1202".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("prop_grip_to_ph_hand_error_mm".into()),
                message: format!("FAIL: {err}"),
                hint: Some(
                    "Emit finite `prop_grip_to_ph_hand_error_mm` in the live QA report.".into(),
                ),
            });
        }
    }

    // 3. active_curled_fingers >= 10
    match require_u64(root, "active_curled_fingers") {
        Ok(v) if v >= MIN_ACTIVE_CURLED_FINGERS => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1203".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("active_curled_fingers".into()),
                message: format!(
                    "PASS: active_curled_fingers = {v} (>= {MIN_ACTIVE_CURLED_FINGERS})"
                ),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1203".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("active_curled_fingers".into()),
                message: format!(
                    "FAIL: active_curled_fingers = {v} (must be >= {MIN_ACTIVE_CURLED_FINGERS})"
                ),
                hint: Some("Ensure procedural grasp synthesis curls at least 10 phalanx joints around the prop.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1203".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("active_curled_fingers".into()),
                message: format!("FAIL: {err}"),
                hint: Some("Emit integer `active_curled_fingers` in the live QA report.".into()),
            });
        }
    }

    // 4. invalid_facial_bindings == 0 AND no forbidden *Eye*/*Brow*/*Lid*/*Skin bindings in facial_roles
    let forbidden_roles = scan_forbidden_facial_roles(root);
    match require_u64(root, "invalid_facial_bindings") {
        Ok(0) if forbidden_roles.is_empty() => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1204".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("invalid_facial_bindings".into()),
                message:
                    "PASS: invalid_facial_bindings = 0 (no forbidden Eye/Brow/Lid/Skin bindings)"
                        .into(),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1204".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("invalid_facial_bindings".into()),
                message: format!(
                    "FAIL: invalid_facial_bindings = {v}, forbidden_facial_roles = {forbidden_roles:?}"
                ),
                hint: Some("Reject *Eye*, *Brow*, *Lid*, and *Skin trap bones in facial role resolution.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1204".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("invalid_facial_bindings".into()),
                message: format!("FAIL: {err} (forbidden_facial_roles = {forbidden_roles:?})"),
                hint: Some("Emit integer `invalid_facial_bindings` in the live QA report.".into()),
            });
        }
    }

    // 5. facial_max_scale_deviation == 0.0
    match require_finite_f64(root, "facial_max_scale_deviation") {
        Ok(0.0) => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1205".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("facial_max_scale_deviation".into()),
                message:
                    "PASS: facial_max_scale_deviation = 0.0 (unity facial bone scale preserved)"
                        .into(),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1205".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("facial_max_scale_deviation".into()),
                message: format!(
                    "FAIL: facial_max_scale_deviation = {v:.6} (must be exactly 0.0)"
                ),
                hint: Some("Never write non-unity scale to facial bones; use translation/rotation or Tier 2 deform fields.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1205".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("facial_max_scale_deviation".into()),
                message: format!("FAIL: {err}"),
                hint: Some(
                    "Emit finite `facial_max_scale_deviation` in the live QA report.".into(),
                ),
            });
        }
    }

    // 6. max_terrain_clearance_error_mm <= 15.0
    match require_finite_f64(root, "max_terrain_clearance_error_mm") {
        Ok(v) if (0.0..=MAX_TERRAIN_CLEARANCE_ERROR_MM).contains(&v) => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1206".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("max_terrain_clearance_error_mm".into()),
                message: format!(
                    "PASS: max_terrain_clearance_error_mm = {v:.2} mm (<= {MAX_TERRAIN_CLEARANCE_ERROR_MM:.1} mm)"
                ),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1206".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("max_terrain_clearance_error_mm".into()),
                message: format!(
                    "FAIL: max_terrain_clearance_error_mm = {v:.2} mm (must be in [0, {MAX_TERRAIN_CLEARANCE_ERROR_MM:.1}] mm)"
                ),
                hint: Some("Check per-foot/knee terrain raycast adaptation and slope grounding.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1206".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("max_terrain_clearance_error_mm".into()),
                message: format!("FAIL: {err}"),
                hint: Some(
                    "Emit finite `max_terrain_clearance_error_mm` in the live QA report.".into(),
                ),
            });
        }
    }

    // 7. obstacle_clip_count == 0
    match require_u64(root, "obstacle_clip_count") {
        Ok(0) => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1207".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("obstacle_clip_count".into()),
                message: "PASS: obstacle_clip_count = 0".into(),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1207".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("obstacle_clip_count".into()),
                message: format!("FAIL: obstacle_clip_count = {v} (must be 0)"),
                hint: Some(
                    "Verify paired staging obstacle clearance solver before scene entry.".into(),
                ),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1207".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("obstacle_clip_count".into()),
                message: format!("FAIL: {err}"),
                hint: Some("Emit integer `obstacle_clip_count` in the live QA report.".into()),
            });
        }
    }

    // 8. seh_fault_count == 0
    let trace_faults = count_trace_seh_faults(root);
    match require_u64(root, "seh_fault_count") {
        Ok(0) if trace_faults == 0 => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1208".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("seh_fault_count".into()),
                message: "PASS: seh_fault_count = 0 (native_trace clean)".into(),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1208".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("seh_fault_count".into()),
                message: format!(
                    "FAIL: seh_fault_count = {v}, native_trace_faults = {trace_faults} (must be 0)"
                ),
                hint: Some(
                    "Inspect native_trace for SEH / access-violation faults during live capture."
                        .into(),
                ),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1208".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("seh_fault_count".into()),
                message: format!("FAIL: {err}"),
                hint: Some("Emit integer `seh_fault_count` in the live QA report.".into()),
            });
        }
    }

    // 9. Optional telemetry gate: wrist_clamped_frames == 0 (when reported)
    if let Some(val) = lookup_non_null(root, "wrist_clamped_frames").or_else(|| {
        root.get("skeleton_player")
            .and_then(|s| s.get("six_dof_wrist_clamped_count"))
            .filter(|v| !v.is_null())
    }) {
        total_gates += 1;
        match parse_u64_value(val, "wrist_clamped_frames") {
            Ok(0) => {
                passed_gates += 1;
                report.push(Diagnostic {
                    code: "I1209".into(),
                    severity: Severity::Info,
                    path: path.clone(),
                    field: Some("wrist_clamped_frames".into()),
                    message: "PASS: wrist_clamped_frames = 0".into(),
                    hint: None,
                });
            }
            Ok(v) => {
                report.push(Diagnostic {
                    code: "E1209".into(),
                    severity: Severity::Error,
                    path: path.clone(),
                    field: Some("wrist_clamped_frames".into()),
                    message: format!("FAIL: wrist_clamped_frames = {v} (must be 0)"),
                    hint: Some("Verify `AlignNormal` free-roll selection and elbow swivel optimization keep wrist within physiological limits.".into()),
                });
            }
            Err(err) => {
                report.push(Diagnostic {
                    code: "E1209".into(),
                    severity: Severity::Error,
                    path: path.clone(),
                    field: Some("wrist_clamped_frames".into()),
                    message: format!("FAIL: {err}"),
                    hint: None,
                });
            }
        }
    }

    // 10. Optional telemetry gate: max_elbow_twist_deg <= 35.0 (or <= 80.0 when non-helper)
    if let Some(val) = lookup_non_null(root, "max_elbow_twist_deg").or_else(|| {
        root.get("skeleton_player")
            .and_then(|s| s.get("max_elbow_twist_deg"))
            .filter(|v| !v.is_null())
    }) {
        total_gates += 1;
        let limit_deg = elbow_twist_limit_deg(root);
        match parse_finite_f64_value(val, "max_elbow_twist_deg") {
            Ok(v) if (0.0..=limit_deg).contains(&v) => {
                passed_gates += 1;
                report.push(Diagnostic {
                    code: "I1210".into(),
                    severity: Severity::Info,
                    path: path.clone(),
                    field: Some("max_elbow_twist_deg".into()),
                    message: format!(
                        "PASS: max_elbow_twist_deg = {v:.2} deg (<= {limit_deg:.1} deg)"
                    ),
                    hint: None,
                });
            }
            Ok(v) => {
                report.push(Diagnostic {
                    code: "E1210".into(),
                    severity: Severity::Error,
                    path: path.clone(),
                    field: Some("max_elbow_twist_deg".into()),
                    message: format!(
                        "FAIL: max_elbow_twist_deg = {v:.2} deg (must be in [0, {limit_deg:.1}] deg)"
                    ),
                    hint: Some("Check forearm pronation sharing (60/40) and passive `RB_*_ForeArmRoll` skin follower.".into()),
                });
            }
            Err(err) => {
                report.push(Diagnostic {
                    code: "E1210".into(),
                    severity: Severity::Error,
                    path: path.clone(),
                    field: Some("max_elbow_twist_deg".into()),
                    message: format!("FAIL: {err}"),
                    hint: None,
                });
            }
        }
    }

    // 11. Informational telemetry: pre_ik_vs_post_ik_err_mm
    if let Some(val) = lookup_non_null(root, "pre_ik_vs_post_ik_err_mm").or_else(|| {
        root.get("skeleton_player")
            .and_then(|s| s.get("pre_ik_vs_post_ik_max_err_mm"))
            .filter(|v| !v.is_null())
    }) {
        if let Ok(v) = parse_finite_f64_value(val, "pre_ik_vs_post_ik_err_mm") {
            report.push(Diagnostic {
                code: "I1211".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("pre_ik_vs_post_ik_err_mm".into()),
                message: format!("INFO: pre_ik_vs_post_ik_err_mm = {v:.2} mm"),
                hint: None,
            });
        }
    }

    if passed_gates == total_gates {
        report.push(Diagnostic {
            code: "I1200".into(),
            severity: Severity::Info,
            path,
            field: Some("summary".into()),
            message: format!(
                "live QA report evaluation passed ({passed_gates}/{total_gates} Epic #17 gates)"
            ),
            hint: None,
        });
    } else {
        report.push(Diagnostic {
            code: "E1200".into(),
            severity: Severity::Error,
            path,
            field: Some("summary".into()),
            message: format!(
                "live QA report evaluation failed ({passed_gates}/{total_gates} Epic #17 gates passed)"
            ),
            hint: Some("Resolve failing E12xx geometric/visual QA gates above.".into()),
        });
    }

    report
}

fn evaluate_live_report_file(options: &QaOptions<'_>) -> DiagnosticReport {
    let path = options.path;
    let path_str = path.display().to_string();
    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            let mut report = DiagnosticReport::new("qa evaluate-live-report");
            report.push(Diagnostic {
                code: "E1200".into(),
                severity: Severity::Error,
                path: Some(path_str),
                field: None,
                message: format!("failed to read live QA report: {e}"),
                hint: Some("Pass a valid path to a `game_qa_report.json` file.".into()),
            });
            return report;
        }
    };

    let parsed: Value = match serde_json::from_str(raw.trim_start_matches('\u{feff}')) {
        Ok(v) => v,
        Err(e) => {
            let mut report = DiagnosticReport::new("qa evaluate-live-report");
            report.push(Diagnostic {
                code: "E1200".into(),
                severity: Severity::Error,
                path: Some(path_str),
                field: None,
                message: format!("failed to parse live QA report JSON: {e}"),
                hint: Some("Ensure the report file is valid JSON.".into()),
            });
            return report;
        }
    };

    evaluate_with_options(&parsed, options)
}

const USAGE: &str = "backlot-cli qa evaluate-live-report <report.json> [--scenario tonic-care] [--strict] [--format human|json]";

#[derive(Debug, PartialEq)]
struct QaOptions<'a> {
    path: &'a Path,
    scenario: bool,
    strict: bool,
}

fn parse_options(args: &[String]) -> Result<QaOptions<'_>, String> {
    let mut args = args.iter().map(String::as_str);
    if args.next() != Some("evaluate-live-report") {
        return Err(USAGE.into());
    }
    let mut scenario = false;
    let mut strict = false;
    let mut format_seen = false;
    let mut path = None;
    while let Some(arg) = args.next() {
        match arg {
            "--strict" if !strict => strict = true,
            "--scenario" if !scenario => {
                if args.next() != Some("tonic-care") {
                    return Err("Expected --scenario tonic-care".into());
                }
                scenario = true;
            }
            "--format" if !format_seen => {
                if !matches!(args.next(), Some("json" | "human")) {
                    return Err("Expected --format human|json".into());
                }
                format_seen = true;
            }
            name if !name.starts_with('-') && !name.is_empty() && path.is_none() => {
                path = Some(Path::new(name))
            }
            _ => return Err(format!("Unexpected argument {arg}. Usage: {USAGE}")),
        }
    }
    Ok(QaOptions {
        path: path.ok_or(USAGE)?,
        scenario,
        strict,
    })
}

fn error_report(code: &str, message: String, path: Option<String>) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("qa evaluate-live-report");
    report.push(Diagnostic {
        code: code.into(),
        severity: Severity::Error,
        path,
        field: None,
        message,
        hint: None,
    });
    report
}

fn evaluate_with_options(root: &Value, options: &QaOptions<'_>) -> DiagnosticReport {
    let path = options.path.display().to_string();
    if options.strict {
        if let Err(message) = strict::validate(root) {
            let mut report = error_report("E1212", message, Some(path));
            if let Some(check) = strict::rejected_window_geometry(root) {
                let (code, severity, message) = match check {
                    Ok(()) => ("I1214", Severity::Info, "Recorded fixed boxes clear over the supplied samples only. Full replay failed.".into()),
                    Err(reason) if reason != report.diagnostics[0].message => (
                        "E1214", Severity::Error, format!("Fixed-box replay: {reason}"),
                    ),
                    Err(_) => return report,
                };
                report.push(Diagnostic {
                    code: code.into(), severity, message, path: None,
                    field: Some("geometry".into()), hint: None,
                });
            }
            return report;
        }
    } else if options.scenario && root["scenario"].as_str() != Some(strict::SCENE) {
        return error_report(
            "E1212",
            format!("Expected scenario {}", strict::SCENE),
            Some(path),
        );
    }
    evaluate_live_report_value(root, Some(&path))
}

pub fn cmd_qa(args: &[String], format: OutputFormat) -> ExitCode {
    let report = if args.first().is_some_and(|s| s == "collect-tonic-care") {
        let mut report =
            collect::run(args).unwrap_or_else(|message| error_report("E1213", message, None));
        report.command = "qa collect-tonic-care".into();
        report
    } else {
        match parse_options(args) {
            Ok(options) => evaluate_live_report_file(&options),
            Err(message) => error_report("E0002", message, None),
        }
    };
    println!("{}", report.render(format));
    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn passing_report() -> Value {
        json!({
            "metrics": {
                "prop_tip_to_mouth_error_mm": 6.4,
                "prop_grip_to_ph_hand_error_mm": 3.2,
                "active_curled_fingers": 14,
                "invalid_facial_bindings": 0,
                "facial_max_scale_deviation": 0.0,
                "max_terrain_clearance_error_mm": 8.5,
                "obstacle_clip_count": 0,
                "seh_fault_count": 0
            },
            "skeleton_target": {
                "facial_roles": [
                    "FB_Jaw_000",
                    "FB_LowerLip_000",
                    "FB_UpperLip_000",
                    "FB_L_CheekOut_000",
                    "FB_R_CheekOut_000"
                ]
            },
            "native_trace": []
        })
    }

    #[test]
    fn valid_report_passes_all_gates() {
        let rep = evaluate_live_report_value(&passing_report(), Some("test.json"));
        assert!(rep.ok, "expected passing report, got {:?}", rep.diagnostics);
    }

    #[test]
    fn fails_when_prop_tip_to_mouth_exceeds_threshold() {
        let mut v = passing_report();
        v["metrics"]["prop_tip_to_mouth_error_mm"] = json!(15.0);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1201"));
    }

    #[test]
    fn fails_when_prop_grip_exceeds_threshold() {
        let mut v = passing_report();
        v["metrics"]["prop_grip_to_ph_hand_error_mm"] = json!(10.0);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1202"));
    }

    #[test]
    fn fails_when_curled_fingers_below_10() {
        let mut v = passing_report();
        v["metrics"]["active_curled_fingers"] = json!(9);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1203"));
    }

    #[test]
    fn fails_when_facial_roles_contain_eye_or_skin_trap() {
        let mut v = passing_report();
        v["skeleton_target"]["facial_roles"] = json!(["FB_Jaw_000", "FACIAL_L_CheekEyeOuterSkin"]);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1204"));
    }

    #[test]
    fn fails_when_facial_scale_deviation_nonzero() {
        let mut v = passing_report();
        v["metrics"]["facial_max_scale_deviation"] = json!(0.05);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1205"));
    }

    #[test]
    fn fails_when_terrain_clearance_exceeds_15mm() {
        let mut v = passing_report();
        v["metrics"]["max_terrain_clearance_error_mm"] = json!(15.1);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1206"));
    }

    #[test]
    fn fails_when_obstacle_clip_nonzero() {
        let mut v = passing_report();
        v["metrics"]["obstacle_clip_count"] = json!(1);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1207"));
    }

    #[test]
    fn fails_when_seh_fault_nonzero() {
        let mut v = passing_report();
        v["metrics"]["seh_fault_count"] = json!(1);
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1208"));
    }

    #[test]
    fn fails_closed_when_required_metrics_missing() {
        let v = json!({ "metrics": { "prop_tip_to_mouth_error_mm": 5.0 } });
        let rep = evaluate_live_report_value(&v, None);
        assert!(!rep.ok);
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1202"));
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1208"));
    }

    #[test]
    fn fails_when_probe_samples_have_nine_bad_and_one_lucky_sample() {
        let mut v = passing_report();
        // Even if scalar metric was cherry-picked to 12.0 mm, multi-sample stats must reject it.
        v["metrics"]["prop_tip_to_mouth_error_mm"] = json!(12.0);
        let mut samples = Vec::new();
        for _ in 0..9 {
            samples.push(json!({
                "ok": true,
                "prop_axial_depth_mm": 12.0,
                "prop_tip_to_mouth_error_mm": 33.0
            }));
        }
        samples.push(json!({
            "ok": true,
            "prop_axial_depth_mm": 15.0,
            "prop_tip_to_mouth_error_mm": 12.0
        }));
        v["probe_samples"] = json!(samples);

        let rep = evaluate_live_report_value(&v, Some("cherry_picked.json"));
        assert!(!rep.ok, "9 bad + 1 lucky sample must fail evaluation");
        assert!(rep.diagnostics.iter().any(|d| d.code == "E1201"));
    }

    #[test]
    fn passes_aligned_multi_sample_report_and_checks_wrist_and_elbow_gates() {
        let mut v = passing_report();
        v["metrics"]["prop_tip_to_mouth_error_mm"] = json!(8.5);
        v["metrics"]["prop_tip_to_mouth_mean_mm"] = json!(8.5);
        v["metrics"]["prop_tip_to_mouth_p95_mm"] = json!(14.2);
        v["metrics"]["prop_tip_to_mouth_max_mm"] = json!(16.8);
        v["metrics"]["wrist_clamped_frames"] = json!(0);
        v["metrics"]["max_elbow_twist_deg"] = json!(12.0);
        v["metrics"]["pre_ik_vs_post_ik_err_mm"] = json!(4.2);
        v["probe_samples"] = json!([
            { "ok": true, "prop_axial_depth_mm": 10.0, "prop_tip_to_mouth_error_mm": 6.0 },
            { "ok": true, "prop_axial_depth_mm": 22.0, "prop_tip_to_mouth_error_mm": 8.0 },
            { "ok": true, "prop_axial_depth_mm": 30.0, "prop_tip_to_mouth_error_mm": 14.2 },
            { "ok": true, "prop_axial_depth_mm": 15.0, "prop_tip_to_mouth_error_mm": 5.8 }
        ]);

        let rep = evaluate_live_report_value(&v, Some("aligned.json"));
        assert!(
            rep.ok,
            "aligned multi-sample report must pass: {:?}",
            rep.diagnostics
        );
        assert!(rep.diagnostics.iter().any(|d| d.code == "I1201"));
        assert!(rep.diagnostics.iter().any(|d| d.code == "I1209"));
        assert!(rep.diagnostics.iter().any(|d| d.code == "I1210"));
        assert!(rep.diagnostics.iter().any(|d| d.code == "I1211"));

        // Wrist clamp > 0 or elbow twist > 35 deg must fail E1209 / E1210.
        let mut bad_wrist = v.clone();
        bad_wrist["metrics"]["wrist_clamped_frames"] = json!(3);
        let rep_w = evaluate_live_report_value(&bad_wrist, None);
        assert!(!rep_w.ok);
        assert!(rep_w.diagnostics.iter().any(|d| d.code == "E1209"));

        let mut bad_elbow = v;
        bad_elbow["metrics"]["max_elbow_twist_deg"] = json!(41.5);
        let rep_e = evaluate_live_report_value(&bad_elbow, None);
        assert!(!rep_e.ok);
        assert!(rep_e.diagnostics.iter().any(|d| d.code == "E1210"));
    }
    fn strict_fixture() -> Value {
        let mut v = passing_report();
        v["scenario"] = json!(strict::SCENE);
        v["evidence_version"] = json!(2);
        v["game_build"] = json!("unit-test");
        // Synthetic fixed obstacle. The shaft has 4 mm of free space at x = ±34 mm.
        v["geometry"] = json!({
            "source": "synthetic", "frame":"world_m", "radius_m": 0.01,
            "player_raw": 1, "player_generation": 2, "prop_raw": 9, "attachment_seq": 7,
            "obstacles": [{"id": 4, "center_world": [0,0,0],
                "half_extents": [0.02,0.02,0.02], "rotation": [0,0,0,1]}]
        });
        v["session_id"] = json!("synthetic");
        v["scene_id"] = json!(1);
        v["target_raw"] = json!(5);
        v["target_generation"] = json!(3);
        v["sample_count"] = json!(11);
        v["dropped_samples"] = json!(0);
        v["stale_samples"] = json!(0);
        v["skeleton_player"] = json!({"has_forearm_roll_helper":true, "facial_roles":[]});
        v["metrics"]["active_curled_fingers"] = json!(19);
        v["metrics"]["contact_sample_count"] = json!(11);
        v["metrics"]["wrist_clamped_frames"] = json!(0);
        v["metrics"]["max_elbow_twist_deg"] = json!(12.0);
        for field in [
            "prop_tip_to_mouth_mean_mm",
            "prop_tip_to_mouth_p95_mm",
            "prop_tip_to_mouth_max_mm",
        ] {
            v["metrics"][field] = json!(6.4);
        }
        let mut entries = Vec::new();
        let mut samples = Vec::new();
        for seq in 2..=12 {
            let mut sample = json!({
                "ok": true, "session_id": "synthetic", "scene_id": 1,
                "target_raw": 5, "target_generation": 3, "tick": seq+23
            });
            let mut entry = sample.clone();
            entry["seq"] = json!(seq);
            entry["op"] = json!("tonic_probe");
            entry["fault"] = json!(false);
            entry["seh_fault"] = json!(false);
            entries.push(entry);
            sample["trace_seq"] = json!(seq);
            sample["pose_tick"] = json!(seq + 23);
            sample["obstacle_scan_tick"] = json!(seq + 23);
            sample["coverage_complete"] = json!(true);
            sample["axis_world_m"] = json!([[0.034, 0, -0.1], [0.034, 0, 0.1]]);
            for key in [
                "player_raw",
                "player_generation",
                "prop_raw",
                "attachment_seq",
            ] {
                sample[key] = v["geometry"][key].clone();
            }
            sample["prop_axial_depth_mm"] = json!(1.0);
            sample["prop_tip_to_mouth_error_mm"] = json!(6.4);
            sample["prop_grip_to_ph_hand_error_mm"] = json!(3.2);
            sample["obstacle_clearance_mm"] = json!(4.0);
            sample["wrist_clamped"] = json!(false);
            sample["active_finger_bones"] = json!([
                "SKEL_R_Finger00",
                "SKEL_R_Finger01",
                "SKEL_R_Finger02",
                "SKEL_R_Finger10",
                "SKEL_R_Finger11",
                "SKEL_R_Finger12",
                "SKEL_R_Finger20",
                "SKEL_R_Finger21",
                "SKEL_R_Finger22",
                "SKEL_R_Finger30",
                "SKEL_R_Finger31",
                "SKEL_R_Finger32",
                "SKEL_R_Finger40",
                "SKEL_R_Finger41",
                "SKEL_R_Finger42",
                "SKEL_L_Finger00",
                "SKEL_L_Finger01",
                "SKEL_L_Finger02",
                "SKEL_L_Finger10"
            ]);
            sample["active_curled_fingers"] = json!(19);
            sample["elbow_twist_deg"] = json!(-12.0);
            sample["terrain_clearance_error_mm"] = json!(-8.5);
            sample["facial_max_scale_deviation"] = json!(0.0);
            samples.push(sample);
        }
        v["native_trace"] = json!({"start_seq":2,"end_seq":12,"entries":entries});
        v["probe_samples"] = json!(samples);
        v
    }

    fn strict_report(v: &Value) -> DiagnosticReport {
        evaluate_with_options(
            v,
            &QaOptions {
                path: Path::new("sample.json"),
                strict: true,
                scenario: true,
            },
        )
    }

    #[test]
    fn strict_requires_observations_and_all_ten_gates() {
        let v = strict_fixture();
        let report = strict_report(&v);
        assert!(report.ok, "{:?}", report.diagnostics);
        assert!(report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("10/10")));
        for path in [
            "/scenario",
            "/evidence_version",
            "/metrics/wrist_clamped_frames",
            "/metrics/max_elbow_twist_deg",
            "/metrics/prop_tip_to_mouth_p95_mm",
            "/native_trace",
            "/native_trace/entries/0/ok",
            "/probe_samples",
            "/probe_samples/0/obstacle_clearance_mm",
            "/probe_samples/0/prop_axial_depth_mm",
        ] {
            let mut bad = v.clone();
            *bad.pointer_mut(path).unwrap() = Value::Null;
            assert!(!strict_report(&bad).ok, "accepted missing {path}");
        }
    }

    #[test]
    fn strict_prevents_cherry_picking_and_summary_drift() {
        for (path, value) in [
            ("/native_trace/entries", json!([])),
            ("/native_trace/entries/0/ok", json!(false)),
            ("/probe_samples/0/ok", json!(false)),
            ("/probe_samples/0/target_raw", json!(99)),
            ("/probe_samples/0/prop_axial_depth_mm", json!(-20.0)),
            ("/probe_samples/0/prop_tip_to_mouth_error_mm", json!(-0.01)),
            ("/probe_samples/0/obstacle_clearance_mm", json!(-1.0)),
            ("/metrics/contact_sample_count", json!(20)),
            ("/metrics/prop_tip_to_mouth_max_mm", json!(1.0)),
            ("/metrics/prop_grip_to_ph_hand_error_mm", json!(2.0)),
            ("/metrics/max_elbow_twist_deg", json!(40.0)),
            ("/metrics/wrist_clamped_frames", json!(1)),
            ("/scenario", json!("other")),
        ] {
            let mut bad = strict_fixture();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!strict_report(&bad).ok, "accepted {path}");
        }
        let mut no_contact = strict_fixture();
        for sample in no_contact["probe_samples"].as_array_mut().unwrap() {
            sample["prop_axial_depth_mm"] = json!(-100);
        }
        assert!(!strict_report(&no_contact).ok);
    }

    #[test]
    fn strict_counts_bones_across_hands_only_during_contact() {
        let mut v = strict_fixture();
        assert_eq!(v["metrics"]["active_curled_fingers"], 19);
        assert!(strict_report(&v).ok);
        for name in [
            "skel_r_finger01",
            "SKEL_R_Finger",
            "SKEL_L_Finger0a",
            "SKEL_X_Finger01",
        ] {
            let mut bad = v.clone();
            bad["probe_samples"][0]["active_finger_bones"][0] = json!(name);
            assert!(!strict_report(&bad).ok, "accepted {name}");
        }
        let mut relaxed = v["probe_samples"][10].clone();
        relaxed["active_curled_fingers"] = json!(0);
        relaxed["active_finger_bones"] = json!([]);
        relaxed["prop_axial_depth_mm"] = json!(-6);
        relaxed["trace_seq"] = json!(13);
        for field in ["tick", "pose_tick", "obstacle_scan_tick"] {
            relaxed[field] = json!(36);
        }
        let mut entry = v["native_trace"]["entries"][10].clone();
        entry["seq"] = json!(13);
        entry["tick"] = json!(36);
        v["native_trace"]["entries"]
            .as_array_mut()
            .unwrap()
            .push(entry);
        v["native_trace"]["end_seq"] = json!(13);
        v["probe_samples"].as_array_mut().unwrap().push(relaxed);
        v["sample_count"] = json!(12);
        assert!(strict_report(&v).ok);
        v["probe_samples"][11]["prop_axial_depth_mm"] = json!(1);
        v["metrics"]["contact_sample_count"] = json!(12);
        assert!(!strict_report(&v).ok);
    }

    #[test]
    fn strict_rejects_incomplete_or_unrelated_capture() {
        for (path, value) in [
            ("/evidence_version", json!(1)),
            ("/game_build", json!(" ")),
            ("/session_id", Value::Null),
            ("/scene_id", json!(0)),
            ("/target_generation", json!(0)),
            ("/target_raw", json!(0)),
            ("/sample_count", json!(12)),
            ("/stale_samples", json!(1)),
            ("/dropped_samples", json!(1)),
            ("/native_trace/start_seq", json!(1)),
            ("/native_trace/end_seq", json!(13)),
            ("/native_trace/entries/1/seq", json!(4)),
            ("/native_trace/entries/1/tick", json!(24)),
            ("/native_trace/entries/0/session_id", json!("other")),
            ("/native_trace/entries/0/op", json!("unrelated")),
            ("/native_trace/entries/0/fault", Value::Null),
            ("/native_trace/entries/0/seh_fault", json!(true)),
            ("/probe_samples/0/trace_seq", json!(3)),
            ("/probe_samples/0/tick", json!(26)),
            ("/probe_samples/0/target_generation", json!(1)),
            ("/probe_samples/0/scene_id", json!(3)),
            ("/probe_samples/0/wrist_clamped", json!(true)),
            ("/probe_samples/0/active_curled_fingers", json!(16)),
            ("/probe_samples/0/active_curled_fingers", json!(13)),
            ("/probe_samples/0/elbow_twist_deg", json!(-13)),
            ("/probe_samples/0/terrain_clearance_error_mm", json!(9)),
            ("/probe_samples/0/facial_max_scale_deviation", json!(0.001)),
            ("/skeleton_player/has_forearm_roll_helper", Value::Null),
            ("/skeleton_player/facial_roles", Value::Null),
            ("/skeleton_player/facial_roles", json!(["FB_Eye"])),
            ("/skeleton_target/facial_roles", json!(["FB_Skin"])),
            ("/skeleton_target/facial_roles", json!([])),
            ("/skeleton_target/facial_roles", json!([" "])),
        ] {
            let mut bad = strict_fixture();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!strict_report(&bad).ok, "accepted {path}");
        }
        let mut duplicate = strict_fixture();
        duplicate["native_trace"]["entries"][1]["tick"] = json!(25);
        duplicate["probe_samples"][1]["tick"] = json!(25);
        assert!(!strict_report(&duplicate).ok);

        let mut missing = strict_fixture();
        missing["probe_samples"].as_array_mut().unwrap().pop();
        missing["sample_count"] = json!(10);
        missing["metrics"]["contact_sample_count"] = json!(10);
        assert!(strict::validate(&missing)
            .unwrap_err()
            .contains("Missing sample"));
        missing["native_trace"]["entries"]
            .as_array_mut()
            .unwrap()
            .pop();
        missing["native_trace"]["end_seq"] = json!(11);
        assert!(!strict_report(&missing).ok);
    }

    #[test]
    fn strict_checks_unrounded_measurements_and_helper_provenance() {
        for (sample_key, measured, summary_key, reported) in [
            (
                "prop_grip_to_ph_hand_error_mm",
                10.0,
                "prop_grip_to_ph_hand_error_mm",
                9.999,
            ),
            ("elbow_twist_deg", -35.001, "max_elbow_twist_deg", 35.0),
            (
                "terrain_clearance_error_mm",
                -15.001,
                "max_terrain_clearance_error_mm",
                15.0,
            ),
        ] {
            let mut bad = strict_fixture();
            for sample in bad["probe_samples"].as_array_mut().unwrap() {
                sample[sample_key] = json!(measured);
            }
            bad["metrics"][summary_key] = json!(reported);
            assert!(!strict_report(&bad).ok, "accepted {sample_key}");
        }
        let mut v = strict_fixture();
        v["metrics"]["max_elbow_twist_deg"] = json!(75);
        v["probe_samples"][0]["elbow_twist_deg"] = json!(-75);
        v["metrics"]["has_forearm_roll_helper"] = json!(false);
        assert!(!strict_report(&v).ok);
        v["skeleton_player"]["has_forearm_roll_helper"] = json!(false);
        assert!(strict_report(&v).ok);
    }

    #[test]
    fn strict_rejects_stale_or_inconsistent_proxy_geometry() {
        for (path, value) in [
            ("/geometry/source", json!(" ")),
            ("/geometry/frame", json!("local")),
            ("/geometry/radius_m", json!(0)),
            ("/geometry/obstacles", json!([])),
            ("/geometry/obstacles/0/rotation", json!([0, 0, 0, 0])),
            ("/geometry/obstacles/0/half_extents/1", json!(-0.1)),
            ("/probe_samples/2/pose_tick", json!(26)),
            ("/probe_samples/2/obstacle_scan_tick", json!(26)),
            ("/probe_samples/2/coverage_complete", json!(false)),
            ("/probe_samples/2/attachment_seq", json!(6)),
            ("/probe_samples/2/player_generation", json!(3)),
            ("/probe_samples/2/prop_raw", json!(8)),
            ("/probe_samples/2/axis_world_m/0/2", json!(-0.101)),
            ("/probe_samples/2/obstacle_clearance_mm", json!(4.01)),
        ] {
            let mut bad = strict_fixture();
            *bad.pointer_mut(path).unwrap() = value;
            assert!(!strict_report(&bad).ok, "accepted {path}");
        }

        let mut gap = strict_fixture();
        gap["native_trace"]["entries"][10]["tick"] = json!(36);
        for key in ["tick", "pose_tick", "obstacle_scan_tick"] {
            gap["probe_samples"][10][key] = json!(36);
        }
        assert!(strict::validate(&gap).unwrap_err().contains("consecutive"));
    }

    #[test]
    fn strict_checks_all_obstacles_and_between_frame_motion() {
        let mut v = strict_fixture();
        let other = json!({"id": 8, "center_world": [0.2,0,0],
            "half_extents": [0.01,0.02,0.02], "rotation": [0,0,0,1]});
        v["geometry"]["obstacles"]
            .as_array_mut()
            .unwrap()
            .insert(0, other);
        assert!(strict_report(&v).ok);

        let mut overlap = v.clone();
        overlap["geometry"]["obstacles"][1]["center_world"][0] = json!(0.004001);
        // 0.001 mm of overlap would round to a reported zero.
        for sample in overlap["probe_samples"].as_array_mut().unwrap() {
            sample["obstacle_clearance_mm"] = json!(0);
        }
        assert!(strict::validate(&overlap)
            .unwrap_err()
            .contains("overlaps obstacle 4"));

        // At x = -34 mm both the shaft and the end caps are clear again.
        // Only the middle of the moving shaft intersects the small box.
        v["probe_samples"][4]["axis_world_m"] = json!([[-0.034, 0, -0.1], [-0.034, 0, 0.1]]);
        assert!(strict::validate(&v)
            .unwrap_err()
            .contains("sweep into samples[4]"));
    }

    #[test]
    fn parse_flags_on_either_side_of_path_and_reject_typos() {
        for line in [
            "evaluate-live-report --scenario tonic-care a.json --strict --format json",
            "evaluate-live-report a.json --strict --scenario tonic-care",
        ] {
            let args: Vec<_> = line.split_whitespace().map(str::to_string).collect();
            assert_eq!(
                parse_options(&args).unwrap(),
                QaOptions {
                    path: Path::new("a.json"),
                    strict: true,
                    scenario: true
                }
            );
        }
        for line in [
            "evaluate-live-report --strict",
            "evaluate-live-report a --strict --strict",
            "evaluate-live-report a --scenario fake",
            "evaluate-live-report a --strcit",
            "evaluate-live-report a b",
            "evaluate-live-report a --format",
            "evaluate-live-report a --scenario",
        ] {
            let args: Vec<_> = line.split_whitespace().map(str::to_string).collect();
            assert!(parse_options(&args).is_err(), "{line}");
        }
    }

    #[test]
    fn archived_summary_is_legacy_evidence_only() {
        let v: Value = serde_json::from_str(include_str!(
            "../../../docs-internal/evidence/2026-12-08-epic34-phase3-phase4/gen21_qa_summary.json"
        ))
        .unwrap();
        assert!(evaluate_live_report_value(&v, None).ok);
        assert!(!strict_report(&v).ok);
    }
}
