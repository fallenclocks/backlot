use std::{path::PathBuf, process::ExitCode};

use backlot_bridge::write_file_atomic_with_backup;
use backlot_stage::Bclip;

use crate::diagnostics::{Diagnostic, DiagnosticReport, OutputFormat, Severity};

#[derive(Debug, Clone)]
pub struct SmoothClipArgs {
    pub input: PathBuf,
    pub out: PathBuf,
    pub key_stride: Option<usize>,
}

/// Re-fit the in-between frames of a `.bclip` that was up-sampled by straight-line blending.
pub fn cmd_smooth_clip(args: &SmoothClipArgs, format: OutputFormat) -> ExitCode {
    let mut report = DiagnosticReport::new("smooth-clip");
    let input_str = args.input.display().to_string();
    let out_str = args.out.display().to_string();
    let fail = |report: &mut DiagnosticReport, code: &str, path: &str, message: String, hint: Option<&str>| {
        report.push(Diagnostic {
            code: code.into(),
            severity: Severity::Error,
            path: Some(path.into()),
            field: None,
            message,
            hint: hint.map(Into::into),
        });
        println!("{}", report.render(format));
        ExitCode::FAILURE
    };

    let clip = match Bclip::load_from_file(&args.input) {
        Ok(clip) => clip,
        Err(e) => {
            return fail(
                &mut report,
                "E0710",
                &input_str,
                format!("failed to parse bclip: {e}"),
                None,
            )
        }
    };

    let stride = match args.key_stride.or_else(|| clip.linear_upsample_stride()) {
        Some(stride) => stride,
        None => {
            return fail(
                &mut report,
                "E0711",
                &input_str,
                "the clip's frames are not straight-line blends of fewer keys; nothing to re-fit"
                    .into(),
                Some("Pass `--key-stride <n>` to treat every n-th frame as a key regardless."),
            )
        }
    };

    let smooth = match clip.smoothed_through_keys(stride) {
        Ok(smooth) => smooth,
        Err(e) => return fail(&mut report, "E0712", &input_str, e.to_string(), None),
    };
    let bytes = match smooth.try_to_bytes() {
        Ok(bytes) => bytes,
        Err(e) => {
            return fail(
                &mut report,
                "E0713",
                &input_str,
                format!("failed to encode the re-fitted bclip: {e}"),
                None,
            )
        }
    };
    if let Some(parent) = args.out.parent().filter(|p| !p.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(e) = write_file_atomic_with_backup(&args.out, &bytes) {
        return fail(
            &mut report,
            "E0714",
            &out_str,
            format!("failed to write bclip: {e}"),
            None,
        );
    }

    let h = smooth.header;
    let frames = h.frame_count as usize;
    report.push(Diagnostic {
        code: "I0710".into(),
        severity: Severity::Info,
        path: Some(out_str),
        field: None,
        message: format!(
            "re-fitted {} of {frames} frame(s) through every {stride}{} frame ({} key poses at {:.1} per second) across {} track(s)",
            frames - frames.div_ceil(stride),
            ordinal_suffix(stride),
            frames.div_ceil(stride),
            h.fps as f32 / stride as f32,
            smooth.tracks.len(),
        ),
        hint: if args.key_stride.is_none() {
            Some(format!("detected the key spacing ({stride} frames) from the clip"))
        } else {
            None
        },
    });
    println!("{}", report.render(format));
    ExitCode::SUCCESS
}

fn ordinal_suffix(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (1, r) if r != 11 => "st",
        (2, r) if r != 12 => "nd",
        (3, r) if r != 13 => "rd",
        _ => "th",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backlot_stage::{BclipFlags, BclipHeader, BclipTrack, BCLIP_VERSION};

    /// Six key poses of a swing, each followed by the straight blend to the next: a looping clip.
    fn doubled_clip() -> Bclip {
        let key = |k: usize| {
            let a = 0.6 * (k as f32 / 6.0 * std::f32::consts::TAU).sin();
            [0.0, 0.0, (0.5 * a).sin(), (0.5 * a).cos()]
        };
        let mut rotations = Vec::new();
        for k in 0..6 {
            let (a, b) = (key(k), key((k + 1) % 6));
            let mid = [0.0, 0.0, a[2] + b[2], a[3] + b[3]];
            let n = (mid[2] * mid[2] + mid[3] * mid[3]).sqrt();
            rotations.push(a);
            rotations.push([0.0, 0.0, mid[2] / n, mid[3] / n]);
        }
        Bclip {
            header: BclipHeader {
                version: BCLIP_VERSION,
                flags: BclipFlags::LOOPING,
                fps: 60,
                bone_count: 1,
                frame_count: 12,
                marker_count: 0,
                reserved: 0,
                duration_ms: 200,
                clip_id_hash: 7,
            },
            tracks: vec![BclipTrack {
                bone_id: 57005,
                translations: None,
                rotations: Some(rotations),
            }],
            root_motion: None,
            markers: Vec::new(),
        }
    }

    #[test]
    fn cli_smooth_clip_refits_a_doubled_clip_and_refuses_one_with_real_in_betweens() {
        let dir = std::env::temp_dir().join(format!(
            "backlot_smooth_clip_cli_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let input = dir.join("doubled.bclip");
        let out = dir.join("smooth.bclip");
        let source = doubled_clip();
        std::fs::write(&input, source.to_bytes()).expect("write input");

        let args = SmoothClipArgs {
            input: input.clone(),
            out: out.clone(),
            key_stride: None,
        };
        assert_eq!(cmd_smooth_clip(&args, OutputFormat::Json), ExitCode::SUCCESS);
        let smooth = Bclip::load_from_file(&out).expect("output parses");
        assert_eq!(smooth.header, source.header);
        let (src, dst) = (
            source.tracks[0].rotations.as_ref().unwrap(),
            smooth.tracks[0].rotations.as_ref().unwrap(),
        );
        assert_eq!(dst[0], Bclip::from_bytes(&source.to_bytes()).unwrap().tracks[0].rotations.as_ref().unwrap()[0]);
        assert!((dst[1][2] - src[1][2]).abs() > 1e-4, "in-between frames are re-fitted");
        assert_eq!(smooth.linear_upsample_stride(), None);

        // Running it again finds nothing left to fix and leaves the file alone.
        let again = SmoothClipArgs {
            input: out.clone(),
            out: out.clone(),
            key_stride: None,
        };
        let before = std::fs::read(&out).unwrap();
        assert_eq!(cmd_smooth_clip(&again, OutputFormat::Json), ExitCode::FAILURE);
        assert_eq!(std::fs::read(&out).unwrap(), before);

        // A stride that does not divide the loop is an error, not a silent partial fit.
        let bad = SmoothClipArgs {
            input,
            out: dir.join("bad.bclip"),
            key_stride: Some(5),
        };
        assert_eq!(cmd_smooth_clip(&bad, OutputFormat::Json), ExitCode::FAILURE);
        assert!(!dir.join("bad.bclip").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
