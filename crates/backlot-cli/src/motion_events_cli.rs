use crate::diagnostics::OutputFormat;
use backlot_stage::{
    motion_events::{motion_events, Events, Options},
    reach_diagnostics::{diagnose, Reach},
    support_alignment::{Contact, Role},
    Bclip,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    clip: PathBuf,
    settings: Role,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    actors: Vec<Actor>,
    #[serde(default)]
    contacts: Vec<Contact>,
    #[serde(default)]
    events: Options,
}

#[derive(Serialize)]
struct Sampling {
    original_frames: u32,
    original_duration_ms: u32,
    retargeted_tpose: bool,
    wrap_segment: bool,
    resampled_endpoint: bool,
    zero_root_track: bool,
}

// Adapt supported BCLP clocks and basis in memory without relaxing align-motion.
// A wrap loop omits the duplicate end key. A full-period nonlooping clip
// interpolates across its complete duration and needs a sample at the endpoint.
fn prepare(clip: &mut Bclip) -> Result<Sampling, String> {
    use backlot_stage::bclip::{BclipFlags, BclipTrack, MAX_BCLIP_FRAMES};
    let h = &clip.header;
    if h.fps == 0 || h.fps > 240 || h.frame_count < 2 || h.flags.contains(BclipFlags::ADDITIVE) {
        return Err("expected an absolute clip with a valid 1..240 Hz clock".into());
    }
    if clip.root_motion.as_ref().is_some_and(|samples| {
        samples
            .iter()
            .any(|s| s.delta_m != [0.; 3] || s.delta_yaw_deg != 0.)
    }) {
        return Err("bake nonzero root motion before diagnosing support".into());
    }
    let fits =
        |n: u32| (f64::from(n) * 1000. / f64::from(h.fps) - f64::from(h.duration_ms)).abs() <= 1.;
    let full = fits(h.frame_count);
    if !full && !fits(h.frame_count - 1) {
        return Err("inconsistent sample clock".into());
    }
    let looping = h.flags.contains(BclipFlags::LOOPING);
    let sampling = Sampling {
        original_frames: h.frame_count,
        original_duration_ms: h.duration_ms,
        retargeted_tpose: h.flags.contains(BclipFlags::TPOSE_REFERENCE),
        wrap_segment: full && looping,
        resampled_endpoint: full && !looping,
        zero_root_track: clip.root_motion.is_some(),
    };
    let n = h.frame_count + u32::from(sampling.resampled_endpoint);
    if n > MAX_BCLIP_FRAMES {
        return Err("too many samples after interpolation".into());
    }
    if sampling.retargeted_tpose || sampling.resampled_endpoint {
        let mut tracks: Vec<_> = clip
            .tracks
            .iter()
            .map(|t| BclipTrack {
                bone_id: t.bone_id,
                translations: None,
                rotations: None,
            })
            .collect();
        let metrics = backlot_bridge::SkeletonMetrics::preset_average();
        for i in 0..n {
            let span = if sampling.wrap_segment { n } else { n - 1 };
            let mut pose = clip
                .sample_with_looping(
                    clip.duration_sec() * (i as f32 / span as f32),
                    sampling.wrap_segment,
                )
                .bone_poses;
            if sampling.retargeted_tpose {
                backlot_bridge::retarget_tpose_overrides_to_default_biped(metrics, &mut pose);
            }
            for (t, p) in tracks.iter_mut().zip(pose) {
                if let Some(x) = p.local_translation {
                    t.translations.get_or_insert_with(Vec::new).push(x);
                }
                if let Some(q) = p.local_rotation {
                    t.rotations.get_or_insert_with(Vec::new).push(q);
                }
            }
        }
        clip.tracks = tracks;
    }
    if sampling.wrap_segment {
        clip.header.duration_ms = (f64::from(n - 1) * 1000. / f64::from(h.fps)).round() as u32;
    }
    clip.header.frame_count = n;
    clip.header.flags = BclipFlags::empty();
    clip.root_motion = None;
    Ok(sampling)
}

#[derive(Debug, Serialize)]
struct SourceKeys {
    frames: u32,
    contact: usize,
    tick: u32,
    peak_after_mm: f32,
    passed: bool,
}

// Only the source key indices are needed for this independent pose check.
// Mapping the span to N-1 ticks preserves the original keys and avoids
// interpolating over short-lived peaks on full-period nonlooping clips.
fn source_keys(
    roles: &[Role],
    clips: &mut [Bclip],
    contacts: &[Contact],
    limit: f32,
) -> Result<SourceKeys, String> {
    for c in clips.iter_mut() {
        c.header.duration_ms =
            ((c.header.frame_count - 1) as f64 * 1000. / f64::from(c.header.fps)).round() as u32;
        prepare(c)?;
    }
    let plan = backlot_stage::support_alignment::align_motion(roles, clips, contacts)?;
    let mut peak = SourceKeys {
        frames: plan.frames.len() as u32,
        tick: 0,
        contact: 0,
        peak_after_mm: 0.,
        passed: plan.peak_after_mm <= limit,
    };
    for f in plan.frames {
        for (i, error) in f.after_mm.into_iter().enumerate() {
            if !error.is_finite() {
                return Err("non-finite source key error".into());
            }
            if error > peak.peak_after_mm {
                peak.tick = f.tick;
                peak.contact = i;
                peak.peak_after_mm = error;
            }
        }
    }
    Ok(peak)
}

#[derive(Serialize)]
struct Report {
    #[serde(skip_serializing_if = "Option::is_none")]
    source_keys: Option<SourceKeys>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gate_passed: Option<bool>,
    sampling: Vec<Sampling>,
    schema_version: u32,
    options: Options,
    events: Events,
    #[serde(skip_serializing_if = "Option::is_none")]
    reach: Option<Reach>,
}

fn inspect(path: &Path, reach: bool, limit: Option<f32>) -> Result<Report, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
        return Err("event manifest exceeds 1 MiB".into());
    }
    let input: Input = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if !(1..=16).contains(&input.actors.len()) {
        return Err("expected one to sixteen actors".into());
    }
    let mut sampling = vec![];
    if limit.is_some() && !reach {
        return Err("a strict gate requires reach analysis".into());
    }
    let mut originals = vec![];
    let mut clock = None;
    let mut roles = vec![];
    let mut clips = vec![];
    for a in input.actors {
        let clip = path.parent().unwrap_or(Path::new(".")).join(a.clip);
        let mut decoded =
            Bclip::load_from_file(&clip).map_err(|e| format!("{}: {e}", clip.display()))?;
        let original = (
            decoded.header.frame_count,
            decoded.header.fps,
            decoded.header.duration_ms,
        );
        if clock
            .replace(original)
            .is_some_and(|first| first != original)
        {
            return Err("actors must share an original sample clock".into());
        }
        if reach
            && !input.contacts.is_empty()
            && !decoded
                .header
                .flags
                .contains(backlot_stage::BclipFlags::LOOPING)
            && decoded.header.fps != 0
            && (f64::from(decoded.header.frame_count) * 1000. / f64::from(decoded.header.fps)
                - f64::from(decoded.header.duration_ms))
            .abs()
                <= 1.
        {
            originals.push(decoded.clone());
        }
        sampling.push(prepare(&mut decoded).map_err(|e| format!("{}: {e}", a.settings.role))?);
        clips.push(decoded);
        roles.push(a.settings);
    }
    if limit.is_some() && input.contacts.is_empty() {
        return Err("a full-take gate requires contact pairs".into());
    }
    let (events, reach) = if reach {
        let (events, report) = diagnose(
            &roles,
            &clips,
            &input.contacts,
            &input.events,
            limit.unwrap_or(5.),
        )?;
        (events, Some(report))
    } else {
        (
            motion_events(&roles, &clips, &input.contacts, &input.events)?,
            None,
        )
    };
    let source_keys = if originals.is_empty() {
        None
    } else {
        Some(source_keys(
            &roles,
            &mut originals,
            &input.contacts,
            limit.unwrap_or(5.),
        )?)
    };
    let gate_passed = reach
        .as_ref()
        .and_then(|r| r.full_passed)
        .map(|passed| passed && source_keys.as_ref().is_none_or(|s| s.passed));
    Ok(Report {
        source_keys,
        gate_passed,
        schema_version: 1,
        sampling,
        options: input.events,
        reach,
        events,
    })
}

fn peak_explanation(peak: &backlot_stage::reach_diagnostics::Peak, limit: f32) -> Option<String> {
    if peak.after_mm <= limit {
        return None;
    }
    use backlot_stage::reach_diagnostics::LimitingBound;
    let reason = match peak.limiting_bound(limit) {
        Some(LimitingBound::MovementBudget(bound)) => format!(
            "The movement budget leaves at least {bound:.3} mm of error. Review root support and permitted joint displacement."
        ),
        Some(LimitingBound::ArmReach(bound)) => format!(
            "Limited arm reach leaves at least {bound:.3} mm of error. Review shoulder placement and wrist targets."
        ),
        None => "Cause unresolved. Check competing contacts and shared root offsets.".into(),
    };
    let excess = peak.after_mm - limit;
    let amount = if excess < 0.001 {
        format!("{excess:.3e}")
    } else {
        format!("{excess:.3}")
    };
    Some(format!(
        "Tick {} exceeds the limit by {amount} mm. {reason}",
        peak.tick
    ))
}

fn worst_contact_line(
    pairs: &[backlot_stage::reach_diagnostics::PairReach],
    contacts: &[backlot_stage::motion_events::Timing],
    limit: f32,
) -> Option<String> {
    let (index, peak) = pairs
        .iter()
        .enumerate()
        .filter_map(|(i, pair)| Some((i, pair.full.peak.as_ref()?)))
        .max_by(|a, b| a.1.after_mm.total_cmp(&b.1.after_mm))?;
    let reason = peak_explanation(peak, limit)?;
    let t = &contacts[index];
    let measured = if peak.after_mm - limit < 0.001 {
        format!("{} mm against {limit} mm", peak.after_mm)
    } else {
        format!("{:.3} mm against {limit:.3} mm", peak.after_mm)
    };
    Some(format!(
        "Worst full-take contact (pair {index}) {}/{} to {}/{} at {measured}. {reason}",
        t.a.role, t.a.bone, t.b.role, t.b.bone
    ))
}

pub(crate) fn run(path: &Path, reach: bool, limit: Option<f32>, format: OutputFormat) -> ExitCode {
    let report = match inspect(path, reach, limit) {
        Ok(report) => report,
        Err(error) => {
            match format {
                OutputFormat::Json => println!("{}", serde_json::json!({"error":error})),
                OutputFormat::Human => eprintln!("Cannot analyze motion. {error}"),
            }
            return ExitCode::from(2);
        }
    };
    match format {
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string(&report).expect("finite motion report")
        ),
        OutputFormat::Human => {
            let e = &report.events;
            println!(
                "{} frames at {} Hz, {} actors",
                e.frames,
                e.fps,
                e.actors.len()
            );
            for a in &e.actors {
                println!(
                    "{} ({})",
                    a.role,
                    if a.canonical_proxy {
                        "canonical proxy"
                    } else {
                        "positional"
                    }
                );
                for b in &a.missing_feet {
                    println!("  {b} missing");
                }
                for s in &a.supports {
                    println!(
                        "  {} {:.3} m ({})",
                        s.bone,
                        s.height_m,
                        if s.estimated_height {
                            "estimated low band"
                        } else {
                            "specified height"
                        }
                    );
                    for w in &s.windows {
                        println!(
                            "    ticks {}..={}  {:.2} mm excursion{}",
                            w.window.first_tick,
                            w.window.last_tick,
                            w.excursion_m * 1000.,
                            if w.sliding { " (sliding)" } else { "" }
                        );
                    }
                    if s.windows.is_empty() {
                        println!("    no candidates");
                    }
                }
            }
            for t in &e.contacts {
                println!(
                    "{}/{} to {}/{}  {} active ticks ({}) {:?}",
                    t.a.role,
                    t.a.bone,
                    t.b.role,
                    t.b.bone,
                    t.active_ticks,
                    if t.annotated {
                        "annotated"
                    } else {
                        "estimated"
                    },
                    t.intervals
                );
            }
            if let Some(keys) = &report.source_keys {
                println!(
                    "Source keys peak {:.3} mm at tick {} of contact {}",
                    keys.peak_after_mm, keys.tick, keys.contact
                );
            }
            if let Some(r) = &report.reach {
                for limb in &r.limbs {
                    println!("{} {} minimum extension slack {:.2} mm at tick {}, flexion slack {:.2} mm at tick {}",limb.role,limb.joint,limb.least_extension_slack_mm,limb.extension_tick,limb.least_flexion_slack_mm,limb.flexion_tick);
                }
                for (role, end) in &r.missing_chains {
                    println!("{role} {end} missing chain");
                }
                if let Some(line) = worst_contact_line(&r.pairs, &e.contacts, r.limit_mm) {
                    println!("{line}");
                }
                for (index, p) in r.pairs.iter().enumerate() {
                    for (label, summary) in [("full", Some(&p.full)), ("active", p.active.as_ref())]
                    {
                        if let Some(s) = summary {
                            let peak = s.peak.as_ref().unwrap();
                            if let Some(w) = &s.shared_root {
                                println!("pair {index} {label} ticks {:?} require at least {:.2} mm peak error with constant root offsets",w.ticks,w.minimum_peak_mm);
                            }
                            println!("pair {index} {label} peak {:.2} mm at tick {}, {}/{} within {:.2} mm, {} budget, {} arm reach, {} unresolved misses",peak.after_mm,peak.tick,s.within_limit,s.samples,r.limit_mm,s.budget_misses,s.arm_reach_misses,s.unresolved_misses);
                        } else {
                            println!("pair {index} {label} no timing evidence");
                        }
                    }
                }
            }
        }
    }
    if limit.is_some() && report.gate_passed != Some(true) {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::bclip::{
        BclipFlags, BclipHeader, BclipTrack, RootMotionSample, BCLIP_VERSION,
    };
    #[test]
    fn explain_peak_only_when_a_bound_proves_the_constraint() {
        use backlot_stage::{reach_bounds::Bounds, reach_diagnostics::Peak};
        let mut peak = Peak {
            tick: 23,
            before_mm: 20.,
            after_mm: 9.,
            bounds: Bounds { budget_mm: 6., anatomy_mm: 7., minimum_mm: 7. },
        };
        assert!(peak_explanation(&peak, 9.).is_none());
        let text = peak_explanation(&peak, 5.).unwrap();
        assert!(text.contains("Tick 23 exceeds the limit by 4.000 mm"));
        assert!(text.contains("movement budget leaves at least 6.000 mm"));
        peak.bounds.budget_mm = 5.005;
        assert!(peak_explanation(&peak, 5.).unwrap().contains("arm reach"));
        peak.bounds.anatomy_mm = 5.;
        peak.bounds.minimum_mm = peak.bounds.budget_mm;
        assert!(peak_explanation(&peak, 5.).unwrap().contains("unresolved"));
    }

    #[test]
    fn worst_contact_reports_the_full_take_pair_and_tiny_excess() {
        use backlot_stage::{
            motion_events::Timing,
            reach_bounds::Bounds,
            reach_diagnostics::{PairReach, Peak, Summary},
            support_alignment::Anchor,
        };
        let summary = |tick, after_mm| Summary {
            peak: Some(Peak {
                tick,
                before_mm: 10.,
                after_mm,
                bounds: Bounds { budget_mm: 0., anatomy_mm: 0., minimum_mm: 0. },
            }),
            ..Summary::default()
        };
        let pairs = [
            PairReach { full: summary(3, 5.0001), active: Some(summary(3, 5.0001)) },
            PairReach { full: summary(8, 5. + 1. / 4096.), active: None },
            PairReach { full: summary(1, 4.), active: None },
        ];
        let contacts = ["left", "right", "center"].map(|role| Timing {
            a: Anchor { role: role.into(), bone: "SKEL_R_Hand".into() },
            b: Anchor { role: "partner".into(), bone: "SKEL_L_Hand".into() },
            detected: vec![],
            annotated: false,
            intervals: vec![],
            active_ticks: 0,
        });
        assert_eq!(
            worst_contact_line(&pairs, &contacts, 5.).unwrap(),
            "Worst full-take contact (pair 1) right/SKEL_R_Hand to partner/SKEL_L_Hand at 5.000244 mm against 5 mm. Tick 8 exceeds the limit by 2.441e-4 mm. Cause unresolved. Check competing contacts and shared root offsets."
        );
    }

    fn fixture() -> Bclip {
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::empty(),
                fps: 10,
                bone_count: 1,
                frame_count: 2,
                marker_count: 0,
                reserved: 950,
                duration_ms: 200,
                clip_id_hash: 7,
            },
            tracks: vec![BclipTrack {
                bone_id: backlot_bridge::bones::SKEL_PELVIS,
                translations: Some(vec![[0.; 3], [1.; 3]]),
                rotations: None,
            }],
            root_motion: None,
            markers: vec![],
        }
    }
    #[test]
    fn full_period_clock_preserves_endpoint_but_does_not_duplicate_loop_seam() {
        let mut c = fixture();
        assert!(prepare(&mut c).unwrap().resampled_endpoint);
        assert_eq!(
            c.tracks[0].translations.as_ref().unwrap(),
            &[[0.; 3], [0.5; 3], [1.; 3]]
        );
        let mut c = fixture();
        c.header.flags = BclipFlags::LOOPING | BclipFlags::TPOSE_REFERENCE;
        assert!(prepare(&mut c).unwrap().wrap_segment);
        assert_eq!((c.header.frame_count, c.header.duration_ms), (2, 100));
        assert_eq!(
            c.tracks[0].translations.as_ref().unwrap(),
            &[[0.; 3], [1.; 3]]
        );
    }
    #[test]
    fn interpolation_does_not_hide_a_short_peak_from_the_gate() {
        let mut c = fixture();
        c.header.frame_count = 3;
        c.header.duration_ms = 100;
        c.header.fps = 30;
        c.tracks[0].translations = Some(vec![[0.; 3]; 3]);
        let mut clips = [c.clone(), c];
        clips[0].tracks[0].translations.as_mut().unwrap()[1][0] = 0.06;
        let input:Input=serde_json::from_str(r#"{"actors":[{"clip":"a","settings":{"role":"a","scale":1.1,"pivot_m":[0,0,0.95],"support":"fixed"}},{"clip":"b","settings":{"role":"b","scale":1,"support":"fixed"}}],"contacts":[{"a":{"role":"a","bone":"SKEL_Pelvis"},"b":{"role":"b","bone":"SKEL_Pelvis"},"weight":1}]}"#).unwrap();
        let roles: Vec<_> = input.actors.into_iter().map(|a| a.settings).collect();
        let mut resampled = clips.clone();
        for c in &mut resampled {
            prepare(c).unwrap();
        }
        let (_, r) = diagnose(&roles, &resampled, &input.contacts, &input.events, 5.).unwrap();
        assert_eq!(r.full_passed, Some(true));
        let keys = source_keys(&roles, &mut clips, &input.contacts, 5.).unwrap();
        assert!(!keys.passed);
        assert_eq!(keys.tick, 1);
        assert!((keys.peak_after_mm - 6.).abs() < 0.001);
    }
    #[test]
    fn rejects_nonzero_root_motion_and_invalid_clocks() {
        let mut c = fixture();
        c.header.duration_ms = 121;
        assert!(prepare(&mut c).is_err());
        c.header.duration_ms = 100;
        c.header.flags = BclipFlags::HAS_ROOT_MOTION;
        c.root_motion = Some(vec![
            RootMotionSample {
                delta_m: [0., 0., 0.001],
                delta_yaw_deg: 0.
            };
            2
        ]);
        assert!(prepare(&mut c).is_err());
        c.root_motion
            .as_mut()
            .unwrap()
            .iter_mut()
            .for_each(|s| s.delta_m = [0.; 3]);
        assert!(prepare(&mut c).unwrap().zero_root_track);
    }
}
