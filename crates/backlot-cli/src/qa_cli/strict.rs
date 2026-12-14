//! Evidence contract for new tonic-care reports. Legacy reports remain readable.
pub(super) mod clearance;
mod replay;

use super::{
    compute_probe_sample_stats, elbow_twist_limit_deg, require_finite_f64, require_u64,
    MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM, MAX_TERRAIN_CLEARANCE_ERROR_MM,
};
use serde_json::Value;

pub(super) const SCENE: &str = "backlot.poc.tonic-care:tonic_care_feed";
pub(super) const MIN_CONTACTS: usize = 11;
const ROUNDING: f64 = 0.005_001;

fn check_summary(root: &Value, key: &str, measured: f64) -> Result<(), String> {
    let reported = require_finite_f64(root, key)?;
    if reported < 0.0 || !measured.is_finite() || (reported - measured).abs() > ROUNDING {
        return Err(format!(
            "{key} disagrees with the observations (reported {reported}, measured {measured})"
        ));
    }
    Ok(())
}

fn validate_trace(root: &Value, samples: &[Value]) -> Result<(), String> {
    let trace = &root["native_trace"];
    let start = trace["start_seq"]
        .as_u64()
        .ok_or("Missing trace start_seq")?;
    let entries = trace["entries"]
        .as_array()
        .filter(|v| !v.is_empty())
        .ok_or("Missing or empty native_trace")?;
    let mut previous_tick = None;
    let mut probe_tick = None;
    let mut probes = samples.iter();
    for (i, entry) in entries.iter().enumerate() {
        let bad = || format!("Failed or malformed native_trace entry {i}");
        let tick = entry["tick"].as_u64().ok_or_else(bad)?;
        let seq = start.checked_add(i as u64).ok_or_else(bad)?;
        let op = entry["op"]
            .as_str()
            .filter(|s| !s.is_empty() && s.trim() == *s)
            .ok_or_else(bad)?;
        if entry["seq"] != seq
            || previous_tick.replace(tick).is_some_and(|t| t > tick)
            || entry["ok"] != true
            || entry["fault"] != false
            || entry["seh_fault"] != false
        {
            return Err(bad());
        }
        if op == "tonic_probe" {
            let sample = probes.next().ok_or("Missing sample for tonic_probe")?;
            if sample["trace_seq"] != seq
                || sample["tick"] != tick
                || probe_tick.replace(tick).is_some_and(|t| t >= tick)
                || ["session_id", "scene_id", "target_raw", "target_generation"]
                    .iter()
                    .any(|&key| entry[key] != root[key] || sample[key] != root[key])
            {
                return Err(format!("Unmatched or stale tonic_probe at sequence {seq}"));
            }
        }
    }
    if probes.len() != 0 || trace["end_seq"] != entries[entries.len() - 1]["seq"] {
        return Err("Incomplete trace or unmatched samples".into());
    }
    Ok(())
}

fn validate_context(root: &Value) -> Result<(), String> {
    if root["scenario"].as_str() != Some(SCENE) || root["evidence_version"].as_u64() != Some(2) {
        return Err(format!("Expected scenario {SCENE} with evidence_version 2"));
    }
    for key in ["session_id", "game_build"] {
        if root[key].as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(format!("Missing or empty {key}"));
        }
    }
    for key in ["scene_id", "target_raw", "target_generation"] {
        if root[key].as_u64().unwrap_or(0) == 0 {
            return Err(format!("Missing or invalid {key}"));
        }
    }
    let helper = "has_forearm_roll_helper";
    let flag = root["skeleton_player"][helper]
        .as_bool()
        .ok_or("Missing forearm helper status")?;
    for source in [root, &root["metrics"]] {
        if source
            .get(helper)
            .is_some_and(|v| v.as_bool() != Some(flag))
        {
            return Err("Conflicting forearm helper status".into());
        }
    }
    for actor in ["skeleton_player", "skeleton_target"] {
        if root[actor]["facial_roles"].as_array().is_none_or(|roles| {
            (actor == "skeleton_target" && roles.is_empty())
                || roles.iter().any(|v| {
                    v.as_str().is_none_or(|s| {
                        s.trim().is_empty() || super::is_forbidden_facial_binding(s)
                    })
                })
        }) {
            return Err(format!(
                "Missing, malformed or forbidden facial roles for {actor}"
            ));
        }
    }
    Ok(())
}

// The capture counts active bones across both hands, not anatomical fingers.
fn active_bone_count(sample: &Value) -> Option<u64> {
    let bones = sample["active_finger_bones"].as_array()?;
    let mut seen = std::collections::HashSet::new();
    for bone in bones {
        let name = bone.as_str()?.to_ascii_lowercase();
        let suffix = name
            .strip_prefix("skel_r_finger")
            .or_else(|| name.strip_prefix("skel_l_finger"))?;
        if suffix.is_empty() || !suffix.bytes().all(|b| b.is_ascii_digit()) || !seen.insert(name) {
            return None;
        }
    }
    sample["active_curled_fingers"]
        .as_u64()
        .filter(|&n| n == bones.len() as u64)
}

/// A rejected capture can still expose a separate fixed-box failure. Never
/// use this partial check as a substitute for full-window validation.
pub(super) fn rejected_window_geometry(root: &Value) -> Option<Result<(), String>> {
    if root["scenario"] != SCENE || root["evidence_version"] != 2 || !root["geometry"].is_object() {
        return None;
    }
    Some(replay::validate(root, root["probe_samples"].as_array()?))
}

pub(super) fn validate(root: &Value) -> Result<(), String> {
    if let Some(error) = root.get("collection_error") {
        return Err(format!("Incomplete collection: {error}"));
    }
    validate_context(root)?;
    let samples = root["probe_samples"]
        .as_array()
        .ok_or("Missing probe_samples")?;
    if root["dropped_samples"] != 0_u64
        || root["stale_samples"] != 0_u64
        || root["sample_count"] != samples.len() as u64
    {
        return Err("Incomplete or stale probe capture".into());
    }
    validate_trace(root, samples)?;
    replay::validate(root, samples)?;
    let mut contacts = 0;
    let mut grip_sum = 0.0;
    let mut observed_clips = 0_u64;
    let mut clamps = 0_u64;
    let mut min_curled = u64::MAX;
    let mut elbow = 0.0_f64;
    let mut terrain = 0.0_f64;
    let mut scale = 0.0_f64;
    for (i, sample) in samples.iter().enumerate() {
        let bad = || format!("Failed or incomplete probe_samples[{i}]");
        if sample["ok"] != true {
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
        clamps += u64::from(sample["wrist_clamped"].as_bool().ok_or_else(bad)?);
        let curled = active_bone_count(sample).ok_or_else(bad)?;
        elbow = elbow.max(number("elbow_twist_deg")?.abs());
        terrain = terrain.max(number("terrain_clearance_error_mm")?.abs());
        scale = scale.max(number("facial_max_scale_deviation")?.abs());
        // A constant summary zero cannot stand in for an observed clearance test.
        let clearance = number("obstacle_clearance_mm")?;
        observed_clips += u64::from(clearance < 0.0);
        if number("prop_axial_depth_mm")? >= -5.0 {
            min_curled = min_curled.min(curled);
            contacts += 1;
            grip_sum += grip;
        }
    }
    if contacts < MIN_CONTACTS || require_u64(root, "contact_sample_count")? != contacts as u64 {
        return Err(format!("Expected at least {MIN_CONTACTS} contact probes and a matching contact_sample_count, observed {contacts}"));
    }
    for (key, observed) in [
        ("obstacle_clip_count", observed_clips),
        ("wrist_clamped_frames", clamps),
        ("active_curled_fingers", min_curled),
    ] {
        if require_u64(root, key)? != observed {
            return Err(format!("{key} disagrees with observations"));
        }
    }
    let grip = grip_sum / contacts as f64;
    // Rounding tolerance applies to summaries only, never to gate thresholds.
    if grip >= MAX_PROP_GRIP_TO_PH_HAND_ERROR_MM
        || elbow > elbow_twist_limit_deg(root)
        || terrain > MAX_TERRAIN_CLEARANCE_ERROR_MM
        || scale != 0.0
    {
        return Err("Observed grip, elbow, terrain or facial scale outside limits".into());
    }
    let (_, mean, p95, max) = compute_probe_sample_stats(root).ok_or("No contact statistics")?;
    for (key, measured) in [
        ("prop_tip_to_mouth_error_mm", mean),
        ("prop_tip_to_mouth_mean_mm", mean),
        ("prop_tip_to_mouth_p95_mm", p95),
        ("prop_tip_to_mouth_max_mm", max),
        ("prop_grip_to_ph_hand_error_mm", grip),
        ("max_elbow_twist_deg", elbow),
        ("max_terrain_clearance_error_mm", terrain),
        ("facial_max_scale_deviation", scale),
    ] {
        check_summary(root, key, measured)?;
    }
    Ok(())
}
