//! Evidence contract for new tonic-care reports. Legacy reports remain readable.
use super::{compute_probe_sample_stats, require_finite_f64, require_u64};
use serde_json::Value;

pub(super) const SCENE: &str = "backlot.poc.tonic-care:tonic_care_feed";
const MIN_CONTACTS: usize = 10;
const ROUNDING_MM: f64 = 0.005_001;

fn check_summary(root: &Value, key: &str, measured: f64) -> Result<(), String> {
    let reported = require_finite_f64(root, key)?;
    if reported < 0.0 || !measured.is_finite() || (reported - measured).abs() > ROUNDING_MM {
        return Err(format!(
            "{key} disagrees with the observations (reported {reported}, measured {measured})"
        ));
    }
    Ok(())
}

pub(super) fn validate(root: &Value) -> Result<(), String> {
    if root["scenario"].as_str() != Some(SCENE) {
        return Err(format!("Expected scenario {SCENE}"));
    }
    if root["evidence_version"].as_u64() != Some(1) {
        return Err("Strict reports require evidence_version 1".into());
    }

    // Both additional gates must run. The original evaluator still owns all thresholds.
    require_u64(root, "wrist_clamped_frames")?;
    require_finite_f64(root, "max_elbow_twist_deg")?;
    let trace = &root["native_trace"];
    let entries = trace
        .as_array()
        .or_else(|| trace["entries"].as_array())
        .filter(|v| !v.is_empty())
        .ok_or("Missing or empty native_trace")?;
    for (i, entry) in entries.iter().enumerate() {
        if entry["ok"].as_bool() != Some(true)
            || entry["seq"].as_u64().is_none()
            || entry["tick"].as_u64().is_none()
            || entry["op"].as_str().is_none_or(|op| op.trim().is_empty())
            || ["fault", "seh_fault"]
                .iter()
                .any(|key| entry.get(*key).is_some_and(|v| v.as_bool() != Some(false)))
        {
            return Err(format!("Failed or malformed native_trace entry {i}"));
        }
    }

    let samples = root["probe_samples"]
        .as_array()
        .ok_or("Missing probe_samples")?;
    let mut contacts = 0;
    let mut grip_sum = 0.0;
    let mut observed_clips = 0_u64;
    let mut target = None;
    for (i, sample) in samples.iter().enumerate() {
        let bad = || format!("Failed or incomplete probe_samples[{i}]");
        let raw = sample["target_raw"]
            .as_u64()
            .filter(|t| *t > 0)
            .ok_or_else(bad)?;
        if sample["ok"].as_bool() != Some(true) || target.replace(raw).is_some_and(|t| t != raw) {
            return Err(bad());
        }
        let number = |name: &str| {
            sample[name]
                .as_f64()
                .filter(|x| x.is_finite())
                .ok_or_else(bad)
        };
        let err = number("prop_tip_to_mouth_error_mm")?;
        let grip = number("prop_grip_to_ph_hand_error_mm")?;
        if err < 0.0 || grip < 0.0 {
            return Err(bad());
        }
        // A constant summary zero cannot stand in for an observed clearance test.
        let clearance = number("obstacle_clearance_mm")?;
        observed_clips += u64::from(clearance < 0.0);
        if number("prop_axial_depth_mm")? >= -5.0 {
            contacts += 1;
            grip_sum += grip;
        }
    }
    if contacts < MIN_CONTACTS || require_u64(root, "contact_sample_count")? != contacts as u64 {
        return Err(format!("Expected at least {MIN_CONTACTS} contact probes and a matching contact_sample_count, observed {contacts}"));
    }
    if require_u64(root, "obstacle_clip_count")? != observed_clips {
        return Err("obstacle_clip_count disagrees with sampled clearances".into());
    }
    let (_, mean, p95, max) = compute_probe_sample_stats(root).ok_or("No contact statistics")?;
    for (key, measured) in [
        ("prop_tip_to_mouth_error_mm", mean),
        ("prop_tip_to_mouth_mean_mm", mean),
        ("prop_tip_to_mouth_p95_mm", p95),
        ("prop_tip_to_mouth_max_mm", max),
        ("prop_grip_to_ph_hand_error_mm", grip_sum / contacts as f64),
    ] {
        check_summary(root, key, measured)?;
    }
    Ok(())
}
