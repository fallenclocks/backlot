use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};
use backlot_bridge::{backup_path_for, bones::bone_name_to_id, write_file_atomic_with_backup};
use backlot_stage::{Bclip, BclipFlags};
use glam::{EulerRot, Quat};
use serde::Deserialize;
use std::{collections::HashSet, fs, io::Read, path::Path, process::ExitCode};

const MAX_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    schema_version: u32,
    rotation: Vec<Rotation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rotation {
    bone: String,
    #[serde(default)]
    interpolation: Interpolation,
    keys: Vec<Key>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Interpolation {
    #[default]
    Smooth,
    Linear,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key {
    frame: usize,
    degrees_xyz: [f32; 3],
}

pub(crate) fn bake(clip: &mut Bclip, source: &str) -> Result<usize, String> {
    let flags = clip.header.flags;
    if flags != BclipFlags::from_bits_truncate(flags.bits())
        || !flags.contains(BclipFlags::TPOSE_REFERENCE)
        || flags.contains(BclipFlags::ADDITIVE)
        || flags.contains(BclipFlags::LOOPING)
    {
        return Err("expected a non-looping, non-additive T-pose clip".into());
    }
    let sheet: Sheet = toml::from_str(source).map_err(|e| e.to_string())?;
    if sheet.schema_version != 1 || !(1..=64).contains(&sheet.rotation.len()) {
        return Err("expected schema_version = 1 and 1..=64 [[rotation]] entries".into());
    }
    let frames = clip.header.frame_count as usize;
    let mut seen = HashSet::new();
    for rotation in sheet.rotation {
        let bone = rotation.bone;
        let id = bone_name_to_id(&bone).ok_or_else(|| format!("unknown canonical bone {bone}"))?;
        if !seen.insert(id) {
            return Err(format!("duplicate rotation for {bone}"));
        }
        let mut tracks = clip.tracks.iter_mut().filter(|t| t.bone_id == id);
        let samples = tracks
            .next()
            .and_then(|t| t.rotations.as_mut())
            .filter(|r| r.len() == frames && tracks.next().is_none())
            .ok_or_else(|| format!("{bone} needs one existing full rotation track"))?;
        let keys = rotation.keys;
        if frames < 2
            || keys.len() < 2
            || keys[0].frame != 0
            || keys.last().unwrap().frame != frames - 1
            || keys.windows(2).any(|w| w[0].frame >= w[1].frame)
        {
            return Err(format!(
                "{bone} needs strictly increasing keys from frame 0 through {}",
                frames.saturating_sub(1)
            ));
        }
        let mut previous: Option<(usize, Quat)> = None;
        for key in keys {
            let [x, y, z] = key.degrees_xyz.map(f32::to_radians);
            if ![x, y, z].iter().all(|v| v.is_finite()) {
                return Err(format!(
                    "{bone} frame {} needs finite degrees_xyz",
                    key.frame
                ));
            }
            let q = Quat::from_euler(EulerRot::XYZ, x, y, z).normalize();
            if let Some((start, from)) = previous {
                for (offset, sample) in samples[start + 1..key.frame].iter_mut().enumerate() {
                    let u = (offset + 1) as f32 / (key.frame - start) as f32;
                    let t = match rotation.interpolation {
                        Interpolation::Smooth => u * u * (3.0 - 2.0 * u),
                        Interpolation::Linear => u,
                    };
                    *sample = from.slerp(q, t).to_array();
                }
            }
            samples[key.frame] = q.to_array();
            previous = Some((key.frame, q));
        }
    }
    Ok(seen.len())
}

fn read_keys(keys: &Path) -> std::io::Result<String> {
    let mut text = String::new();
    fs::File::open(keys)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(std::io::Error::other("key file exceeds 1 MiB"));
    }
    Ok(text)
}

pub fn run(input: &Path, keys: &Path, out: &Path, format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("key-clip");
    let result = (|| {
        if !out
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("bclip"))
        {
            return Err((
                "E0724",
                out,
                "output must have a .bclip extension".to_string(),
            ));
        }
        let mut clip = Bclip::load_from_file(input).map_err(|e| ("E0720", input, e.to_string()))?;
        let text = read_keys(keys).map_err(|e| ("E0721", keys, e.to_string()))?;
        let count = bake(&mut clip, &text).map_err(|e| ("E0722", keys, e))?;
        let bytes = clip
            .try_to_bytes()
            .map_err(|e| ("E0723", out, e.to_string()))?;
        let source = keys
            .canonicalize()
            .map_err(|e| ("E0721", keys, e.to_string()))?;
        for path in [out, &backup_path_for(out)] {
            match path.canonicalize() {
                Ok(p) if p == source => {
                    return Err((
                        "E0724",
                        out,
                        "output or backup would replace the key source".to_string(),
                    ))
                }
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(("E0724", out, e.to_string()))
                }
                _ => {}
            }
        }
        write_file_atomic_with_backup(out, &bytes).map_err(|e| ("E0725", out, e.to_string()))?;
        Ok(format!(
            "Baked {count} rotation track(s) over {} frames from {}",
            clip.header.frame_count,
            keys.display()
        ))
    })();
    let (severity, code, path, message, status) = match result {
        Ok(message) => (Severity::Info, "I0720", out, message, ExitCode::SUCCESS),
        Err((code, path, message)) => (Severity::Error, code, path, message, ExitCode::FAILURE),
    };
    report.push(Diagnostic {
        code: code.into(),
        severity,
        path: Some(path.display().to_string()),
        field: None,
        message,
        hint: None,
    });
    println!("{}", report.render(format));
    status
}
