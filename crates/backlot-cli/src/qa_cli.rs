use std::{fs, path::Path, process::ExitCode};

use serde_json::Value;

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

/// Epic #17 hard pass/fail thresholds for live visual & geometric QA reports.
pub const MAX_PROP_TIP_TO_MOUTH_ERROR_MM: f64 = 15.0;
pub const MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM: f64 = 10.0;
pub const MIN_ACTIVE_CURLED_FINGERS: u64 = 10;
pub const MAX_TERRAIN_CLEARANCE_ERROR_MM: f64 = 15.0;

fn lookup_field<'a>(root: &'a Value, key: &str) -> Option<&'a Value> {
    root.get("metrics")
        .and_then(|m| m.get(key))
        .or_else(|| root.get(key))
}

fn require_finite_f64(root: &Value, key: &str) -> Result<f64, String> {
    let Some(val) = lookup_field(root, key) else {
        return Err(format!("missing required metric `{key}`"));
    };
    let Some(n) = val.as_f64() else {
        return Err(format!("metric `{key}` must be a finite number (got {val})"));
    };
    if !n.is_finite() {
        return Err(format!("metric `{key}` is non-finite ({n})"));
    }
    Ok(n)
}

fn require_u64(root: &Value, key: &str) -> Result<u64, String> {
    let Some(val) = lookup_field(root, key) else {
        return Err(format!("missing required metric `{key}`"));
    };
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
            e.get("seh_fault").and_then(|v| v.as_bool()).unwrap_or(false)
                || e.get("fault").and_then(|v| v.as_bool()).unwrap_or(false)
        })
        .count() as u64
}

/// Evaluate a parsed live QA report JSON value against all Epic #17 hard pass/fail gates.
pub fn evaluate_live_report_value(root: &Value, path_label: Option<&str>) -> DiagnosticReport {
    let mut report = DiagnosticReport::new("qa evaluate-live-report");
    let path = path_label.map(str::to_string);

    let mut passed_gates = 0u32;
    let total_gates = 8u32;

    // 1. prop_tip_to_mouth_error_mm < 15.0
    match require_finite_f64(root, "prop_tip_to_mouth_error_mm") {
        Ok(v) if (0.0..MAX_PROP_TIP_TO_MOUTH_ERROR_MM).contains(&v) => {
            passed_gates += 1;
            report.push(Diagnostic {
                code: "I1201".into(),
                severity: Severity::Info,
                path: path.clone(),
                field: Some("prop_tip_to_mouth_error_mm".into()),
                message: format!(
                    "PASS: prop_tip_to_mouth_error_mm = {v:.2} mm (< {MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1} mm)"
                ),
                hint: None,
            });
        }
        Ok(v) => {
            report.push(Diagnostic {
                code: "E1201".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("prop_tip_to_mouth_error_mm".into()),
                message: format!(
                    "FAIL: prop_tip_to_mouth_error_mm = {v:.2} mm (must be in [0, {MAX_PROP_TIP_TO_MOUTH_ERROR_MM:.1}) mm)"
                ),
                hint: Some("Check live mouth landmark resolution and hand/arm IK corridor alignment.".into()),
            });
        }
        Err(err) => {
            report.push(Diagnostic {
                code: "E1201".into(),
                severity: Severity::Error,
                path: path.clone(),
                field: Some("prop_tip_to_mouth_error_mm".into()),
                message: format!("FAIL: {err}"),
                hint: Some("Emit finite `prop_tip_to_mouth_error_mm` in the live QA report.".into()),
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
                hint: Some("Emit finite `prop_grip_to_ph_hand_error_mm` in the live QA report.".into()),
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
                message: "PASS: invalid_facial_bindings = 0 (no forbidden Eye/Brow/Lid/Skin bindings)".into(),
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
                message: "PASS: facial_max_scale_deviation = 0.0 (unity facial bone scale preserved)".into(),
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
                hint: Some("Emit finite `facial_max_scale_deviation` in the live QA report.".into()),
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
                hint: Some("Emit finite `max_terrain_clearance_error_mm` in the live QA report.".into()),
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
                hint: Some("Verify paired staging obstacle clearance solver before scene entry.".into()),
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
                hint: Some("Inspect native_trace for SEH / access-violation faults during live capture.".into()),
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

pub fn evaluate_live_report_file(path: &Path) -> DiagnosticReport {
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

    evaluate_live_report_value(&parsed, Some(&path_str))
}

pub fn cmd_qa(args: &[String], format: OutputFormat) -> ExitCode {
    let positional: Vec<&str> = {
        let mut out = Vec::new();
        let mut i = 0;
        while i < args.len() {
            if args[i] == "--format" {
                i += 2;
                continue;
            }
            if !args[i].starts_with("--") {
                out.push(args[i].as_str());
            }
            i += 1;
        }
        out
    };

    match positional.first().copied() {
        Some("evaluate-live-report") => {
            let Some(report_path) = positional.get(1) else {
                let mut report = DiagnosticReport::new("qa evaluate-live-report");
                report.push(Diagnostic {
                    code: "E0002".into(),
                    severity: Severity::Error,
                    path: None,
                    field: None,
                    message: "usage: backlot-cli qa evaluate-live-report <report.json> [--format human|json]".into(),
                    hint: Some("Provide a path to a live QA report JSON file.".into()),
                });
                println!("{}", report.render(format));
                return ExitCode::FAILURE;
            };
            let report = evaluate_live_report_file(Path::new(report_path));
            println!("{}", report.render(format));
            if report.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        _ => {
            let mut report = DiagnosticReport::new("qa");
            report.push(Diagnostic {
                code: "E0002".into(),
                severity: Severity::Error,
                path: None,
                field: None,
                message: "usage: backlot-cli qa evaluate-live-report <report.json> [--format human|json]".into(),
                hint: Some("Supported `qa` subcommand: `evaluate-live-report`.".into()),
            });
            println!("{}", report.render(format));
            ExitCode::FAILURE
        }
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
}
