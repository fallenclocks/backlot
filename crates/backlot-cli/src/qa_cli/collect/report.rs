use super::{strict, Recording};
use crate::qa_cli::{compute_probe_sample_stats, is_forbidden_facial_binding};
use backlot_bridge::{
    bones::{PH_R_HAND, RAGE9_BIPED_V1_FINGER_BONES, SKEL_HEAD},
    hash_canonical_str, joaat,
    pose_capture::*,
};
use glam::DVec3;
use serde_json::{json, Value};

/// Max depth in the tonic-care mouth_entry socket, in meters.
const MAX_DEPTH: f64 = 0.065;

fn verify_boxes(p: &PoseCapturePlan, boxes: &[ObservedBox], first: Option<u64>) -> bool {
    boxes.len() == p.expected_boxes
        && boxes.iter().zip(&p.objects).all(|(b, id)| {
            Some(b.tick) == first
                && b.raw == id.raw
                && b.model_hash == id.model_hash
                && b.center_world.iter().all(|n| n.is_finite())
                && b.half_extents.iter().all(|n| n.is_finite() && *n > 0.0)
                && (glam::DQuat::from_array(b.rotation.map(f64::from)).length() - 1.0).abs() <= 1e-3
        })
}

fn v(p: [f32; 3]) -> DVec3 {
    DVec3::from_array(p.map(f64::from))
}

fn measure(
    sample: &mut Value,
    p: &PoseCapturePlan,
    a: &PoseAttempt,
    boxes: &[ObservedBox],
) -> Result<(), &'static str> {
    if a.failure.is_some() || !a.coverage_complete || a.obstacle_scan_tick != Some(a.tick) {
        return Err("failed observation or incomplete coverage");
    }
    let pose = a.pose.ok_or("missing observed pose")?;
    let q = pose.query;
    let contact = a.solver_contact.ok_or("missing selected solver contact")?;
    if q.tick != a.tick
        || q.scene_id != p.scene_id
        || q.player != p.player
        || q.target != p.target
        || q.model_hash != joaat(&p.prop_model)
        || q.prop_hash != hash_canonical_str(&p.prop_model)
        || q.target_bone != SKEL_HEAD
        || pose.socket_bone != PH_R_HAND
        || contact.tick != a.tick
        || !contact.depth_m.is_finite()
        || !contact.radial_offset_m.iter().all(|x| x.is_finite())
    {
        return Err("stale or unrelated pose, contact or socket");
    }
    let axis = a.axis_world_m.ok_or("missing capsule axis")?;
    if p.world_axis(&pose) != Some(axis) {
        return Err("axis disagrees with calibration and observed frame");
    }
    let [base, tip] = axis.map(v);
    let radius = f64::from(p.radius_m);
    let mut clearance = f64::INFINITY;
    for b in boxes {
        let distance = strict::clearance::capsule_obb_clearance_m(
            base.to_array(),
            tip.to_array(),
            radius,
            b.center_world.map(f64::from),
            b.half_extents.map(f64::from),
            b.rotation.map(f64::from),
        )
        .ok_or("invalid oriented box")?;
        clearance = clearance.min(distance * 1000.0);
    }
    if !clearance.is_finite() {
        return Err("missing clearance");
    }
    sample["obstacle_clearance_mm"] = json!(clearance);

    let rig = a.rig.ok_or("missing native rig measurements")?;
    let arm = a.arm.ok_or("missing Stage 1 right-arm solve")?;
    if rig.tick != a.tick
        || arm.tick != a.tick
        || !arm.elbow_twist_deg.is_finite()
        || !rig.observed_elbow_twist_deg.is_finite()
        || !rig.terrain_clearance_error_mm.is_finite()
        || !rig.facial_max_scale_deviation.is_finite()
        || rig.facial_max_scale_deviation < 0.0
        || rig.active_finger_mask >> RAGE9_BIPED_V1_FINGER_BONES.len() != 0
    {
        return Err("malformed or stale rig or arm observations");
    }
    let upper = v(rig.lip_upper_world_m);
    let lower = v(rig.lip_lower_world_m);
    if !upper.is_finite()
        || !lower.is_finite()
        || upper == DVec3::ZERO
        || lower == DVec3::ZERO
        || upper == lower
    {
        return Err("unobserved mouth");
    }
    let mouth = (upper + lower) * 0.5;
    let dir = (tip - base).try_normalize().ok_or("degenerate prop axis")?;
    let delta = tip - mouth;
    let depth = delta.dot(dir);
    // The lip midpoint defines the contact surface. Use the head reference
    // only to reject a reversed or sideways probe claiming inward depth.
    if depth >= -0.005 && dir.dot(v(pose.target_world_m) - mouth) <= 0.0 {
        return Err("contact axis does not point inward");
    }
    let tip_error = (delta - dir * depth.clamp(0.0, MAX_DEPTH)).length();
    let hand = v(pose.socket_world_m);
    let station = (hand - base).dot(dir).clamp(0.0, tip.distance(base));
    let grip = (hand.distance(base + dir * station) - radius).max(0.0);
    let fingers: Vec<_> = RAGE9_BIPED_V1_FINGER_BONES
        .iter()
        .enumerate()
        .filter_map(|(i, (name, _))| (rig.active_finger_mask & (1 << i) != 0).then_some(name))
        .collect();
    sample["prop_tip_to_mouth_error_mm"] = json!(1000.0 * tip_error);
    sample["prop_axial_depth_mm"] = json!(1000.0 * depth);
    sample["prop_grip_to_ph_hand_error_mm"] = json!(1000.0 * grip);
    sample["active_curled_fingers"] = json!(fingers.len());
    sample["active_finger_bones"] = json!(fingers);
    sample["wrist_clamped"] = json!(arm.wrist_clamped);
    sample["elbow_twist_deg"] = json!(rig.observed_elbow_twist_deg);
    sample["terrain_clearance_error_mm"] = json!(rig.terrain_clearance_error_mm);
    sample["facial_max_scale_deviation"] = json!(rig.facial_max_scale_deviation);
    Ok(())
}

/// Charge intervening worker faults to the next probe. Never infer a clean
/// interval from missing, reset, or regressing counters.
fn fault_delta(previous: Option<ProbeCounters>, interval: ProbeInterval) -> Option<(bool, u64)> {
    let start = previous.unwrap_or(interval.before);
    let ordered = |a: ProbeCounters, b: ProbeCounters| {
        a.native_failures <= b.native_failures
            && a.hook_errors <= b.hook_errors
            && a.caught_seh <= b.caught_seh
    };
    let end = interval.after;
    (ordered(start, interval.before) && ordered(interval.before, end)).then(|| {
        (
            end.native_failures != start.native_failures || end.hook_errors != start.hook_errors,
            end.caught_seh - start.caught_seh,
        )
    })
}

pub(super) fn build(r: &Recording, game_build: &str, mut problem: Option<String>) -> Value {
    let p = &r.plan;
    let page = r.page.as_deref();
    let boxes = page.map_or(&[][..], |p| p.boxes.as_slice());
    let bindings = page.and_then(|p| p.rig_bindings.as_deref());
    let first_complete = r
        .attempts
        .iter()
        .find(|a| a.coverage_complete && a.failure.is_none())
        .map(|a| a.tick);
    if let Err(e) = r.finish() {
        problem.get_or_insert(e);
    }
    if !verify_boxes(p, boxes, first_complete) {
        problem.get_or_insert("missing or mismatched surveyed boxes".into());
    }
    let first = r.attempts.iter().find_map(|a| a.pose);
    let obstacles: Vec<_> = boxes
        .iter()
        .map(|b| {
            json!({
                "id":b.raw,"model_hash":b.model_hash,"center_world":b.center_world.map(f64::from),
                "half_extents":b.half_extents.map(f64::from),"rotation":b.rotation.map(f64::from)
            })
        })
        .collect();
    let mut report = json!({
        "evidence_version":2,"session_id":p.session_id,"game_build":game_build,"scenario":p.scenario,
        "scene_id":p.scene_id,"target_raw":p.target.raw,"target_generation":p.target.gen,
        "sample_count":r.attempts.len(),"dropped_samples":page.map(|b|b.dropped),"stale_samples":page.map(|b|b.stale),
        "capture":{"id":r.id,"plan":p,"adapter":r.status.game_build,"core_generation":r.status.core_generation,
            "phase":page.map(|b|b.phase),"stopped":page.and_then(|b|b.stopped),
            "latest_seq":page.map(|b|b.latest_seq),"gaps":page.map(|b|b.gaps),"failed":page.map(|b|b.failed),
            "box_reference_tick": boxes.first().map(|b| b.tick)},
        "geometry":{"source":p.calibration_source,"coverage_source":p.coverage_source,"frame":"world_m",
            "radius_m":f64::from(p.radius_m),"obstacles":obstacles,"player_raw":p.player.raw,
            "player_generation":p.player.gen,"prop_raw":first.map(|v|v.prop_raw),"attachment_seq":first.map(|v|v.attachment_seq)}
    });
    if let Some(b) = bindings.filter(|b| {
        b.player_signature != 0 && b.target_signature != 0 && b.target.iter().next().is_some()
    }) {
        report["skeleton_player"] = json!({"signature":b.player_signature,"has_forearm_roll_helper":b.has_forearm_roll_helper,"facial_roles":b.player});
        report["skeleton_target"] = json!({"signature":b.target_signature,"facial_roles":b.target});
    } else {
        problem.get_or_insert("missing rig bindings or signatures".into());
    }
    let mut entries = Vec::new();
    let mut samples = Vec::new();
    let mut previous = None;
    let mut last_tick: Option<u64> = None;
    let mut seh_count = 0_u64;
    for (i, a) in r.attempts.iter().enumerate() {
        let mut sample = json!({
            "session_id":p.session_id,"scene_id":p.scene_id,"target_raw":p.target.raw,
            "target_generation":p.target.gen,"tick":a.tick,"trace_seq":a.trace_seq,
            "player_raw":p.player.raw,"player_generation":p.player.gen,"prop_raw":a.pose.map(|p|p.prop_raw),
            "attachment_seq":a.pose.map(|p|p.attachment_seq),"pose_tick":a.pose.map(|p|p.query.tick),
            "obstacle_scan_tick":a.obstacle_scan_tick,"coverage_complete":a.coverage_complete,
            "axis_world_m":a.axis_world_m.map(|axis| axis.map(|point|point.map(f64::from))),
            "observation":a
        });
        let faults = a.faults.and_then(|f| fault_delta(previous, f));
        previous = a.faults.map(|f| f.after);
        if let Some((_, count)) = faults {
            if let Some(total) = seh_count.checked_add(count) {
                seh_count = total;
            } else {
                problem.get_or_insert("fault counter overflow".into());
            }
        }
        let mut result = measure(&mut sample, p, a, boxes);
        if a.trace_seq != i as u64 + 1
            || a.tick == 0
            || last_tick
                .replace(a.tick)
                .is_some_and(|t| t.checked_add(1) != Some(a.tick))
        {
            result = Err("duplicate, missing or out-of-order tick or trace sequence");
        } else if faults.is_none() {
            result = Err("missing or regressing fault counters");
        }
        let ok = result.is_ok() && faults == Some((false, 0));
        if let Err(reason) = result {
            sample["error"] = json!(reason);
            problem.get_or_insert_with(|| format!("probe {}: {reason}", a.trace_seq));
        }
        sample["ok"] = json!(ok);
        entries.push(json!({"op":"tonic_probe","seq":a.trace_seq,"tick":a.tick,
            "session_id":p.session_id,"scene_id":p.scene_id,"target_raw":p.target.raw,"target_generation":p.target.gen,
            "ok":ok,"fault":faults.map(|f|f.0),"seh_fault":faults.map(|f|f.1>0)}));
        samples.push(sample);
    }
    report["native_trace"] = json!({"start_seq":r.attempts.first().map(|a|a.trace_seq),
        "end_seq":r.attempts.last().map(|a|a.trace_seq),"entries":entries});
    for endpoint in [samples.first(), samples.last()] {
        if !endpoint
            .and_then(|s| s["prop_axial_depth_mm"].as_f64())
            .is_some_and(|depth| depth < -5.0)
        {
            problem.get_or_insert(
                "window must begin before contact and continue through release".into(),
            );
        }
    }
    report["probe_samples"] = Value::Array(samples);
    if let Some(reason) = problem {
        report["collection_error"] = json!(reason);
    } else if let Some(b) = bindings {
        report["metrics"] = metrics(&report, b, seh_count);
    }
    report
}

fn metrics(report: &Value, b: &RigBindings, seh_count: u64) -> Value {
    let rows = report["probe_samples"]
        .as_array()
        .expect("constructed sample list");
    // Gate summaries never silently select a successful subset or fall back
    // to non-contact rows. Strict validation still checks the entire trace.
    if rows.iter().any(|s| s["ok"] != true) {
        return Value::Null;
    }
    let contacts: Vec<_> = rows
        .iter()
        .filter(|s| s["prop_axial_depth_mm"].as_f64().is_some_and(|d| d >= -5.0))
        .collect();
    if contacts.is_empty() {
        return Value::Null;
    }
    let Some((_, mean, p95, max)) = compute_probe_sample_stats(report) else {
        return Value::Null;
    };
    let grip = contacts
        .iter()
        .map(|s| s["prop_grip_to_ph_hand_error_mm"].as_f64().unwrap())
        .sum::<f64>()
        / contacts.len() as f64;
    let peak = |key: &str| {
        rows.iter()
            .map(|s| s[key].as_f64().unwrap().abs())
            .fold(0.0, f64::max)
    };
    json!({
        "contact_sample_count":contacts.len(),
        "prop_tip_to_mouth_error_mm":mean,"prop_tip_to_mouth_mean_mm":mean,
        "prop_tip_to_mouth_p95_mm":p95,"prop_tip_to_mouth_max_mm":max,
        "prop_grip_to_ph_hand_error_mm":grip,
        "active_curled_fingers":contacts.iter().filter_map(|s|s["active_curled_fingers"].as_u64()).min(),
        "wrist_clamped_frames":rows.iter().filter(|s|s["wrist_clamped"]==true).count(),
        "max_elbow_twist_deg":peak("elbow_twist_deg"),
        "max_terrain_clearance_error_mm":peak("terrain_clearance_error_mm"),
        "facial_max_scale_deviation":peak("facial_max_scale_deviation"),
        "obstacle_clip_count":rows.iter().filter(|s|s["obstacle_clearance_mm"].as_f64().is_some_and(|x|x<0.0)).count(),
        "invalid_facial_bindings":b.player.iter().chain(b.target.iter()).filter(|n|is_forbidden_facial_binding(n)).count(),
        "seh_fault_count":seh_count
    })
}
