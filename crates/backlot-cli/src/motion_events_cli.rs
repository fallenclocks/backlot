use crate::diagnostics::OutputFormat;
use backlot_stage::{
    motion_events::{motion_events, Events, Options},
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

#[derive(Serialize)]
struct Report {
    sampling: Vec<Sampling>,
    schema_version: u32,
    options: Options,
    events: Events,
}

fn inspect(path: &Path) -> Result<Report, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
        return Err("event manifest exceeds 1 MiB".into());
    }
    let input: Input = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if !(1..=16).contains(&input.actors.len()) {
        return Err("expected one to sixteen actors".into());
    }
    let mut sampling = vec![];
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
        sampling.push(prepare(&mut decoded).map_err(|e| format!("{}: {e}", a.settings.role))?);
        clips.push(decoded);
        roles.push(a.settings);
    }
    let events = motion_events(&roles, &clips, &input.contacts, &input.events)?;
    Ok(Report {
        schema_version: 1,
        sampling,
        options: input.events,
        events,
    })
}

pub(crate) fn run(path: &Path, format: OutputFormat) -> ExitCode {
    let report = match inspect(path) {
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
        }
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::bclip::{
        BclipFlags, BclipHeader, BclipTrack, RootMotionSample, BCLIP_VERSION,
    };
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
