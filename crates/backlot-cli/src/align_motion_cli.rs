use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use backlot_stage::{
    support_alignment::{align_motion, AlignmentPlan, Contact, Role},
    Bclip,
};
use serde::Deserialize;

use crate::diagnostics::OutputFormat;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    actors: Vec<Actor>,
    contacts: Vec<Contact>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Actor {
    clip: PathBuf,
    settings: Role,
}

fn load(path: &Path) -> Result<AlignmentPlan, String> {
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
        return Err("alignment manifest exceeds 1 MiB".into());
    }
    let input: Input = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if !(2..=16).contains(&input.actors.len()) {
        return Err("expected 2 to 16 actors".into());
    }
    let dir = path.parent().unwrap_or(Path::new("."));
    let mut clips = Vec::new();
    let mut roles = Vec::new();
    for actor in input.actors {
        let source = dir.join(actor.clip);
        clips.push(
            Bclip::load_from_file(&source).map_err(|e| format!("{}: {e}", source.display()))?,
        );
        roles.push(actor.settings);
    }
    align_motion(&roles, &clips, &input.contacts)
}

pub(crate) fn run(path: &Path, max_error_mm: Option<f32>, format: OutputFormat) -> ExitCode {
    let result = if max_error_mm.is_some_and(|v| !v.is_finite() || v < 0.) {
        Err("expected a nonnegative finite error limit".to_owned())
    } else {
        load(path)
    };
    let plan = match result {
        Ok(plan) => plan,
        Err(message) => {
            match format {
                OutputFormat::Json => {
                    println!("{}", serde_json::json!({"ok":false,"error":message}))
                }
                OutputFormat::Human => eprintln!("Cannot align motion. {message}"),
            }
            return ExitCode::from(2);
        }
    };
    let ok = max_error_mm.is_none_or(|v| plan.peak_after_mm <= v);
    match format {
        OutputFormat::Json => println!(
            "{}",
            serde_json::json!({"ok":ok,"max_error_mm":max_error_mm,"plan":plan})
        ),
        OutputFormat::Human => {
            println!("{} frames at {} Hz, RMS gap error {:.3} -> {:.3} mm, peak {:.3} -> {:.3} mm, {} samples worsened",
                plan.frames.len(),plan.fps,plan.rms_before_mm,plan.rms_after_mm,plan.peak_before_mm,plan.peak_after_mm,plan.worse_samples);
            for (name, offset) in &plan.root_offsets_m {
                println!("{name} root offset {offset:?} m");
            }
            if !ok {
                eprintln!("Peak gap error exceeds the requested limit.");
            }
        }
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
