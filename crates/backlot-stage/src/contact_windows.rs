//! Offline detection of contiguous contact or support in uniformly sampled tracks.

use glam::Vec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub enter_m: f32,
    pub exit_m: f32,
    pub enter_speed_m_s: f32,
    pub exit_speed_m_s: f32,
    pub min_ms: u32,
}

/// Zero-based inclusive ticks. Duration is elapsed time between the endpoints.
#[derive(Clone, Debug, Serialize)]
pub struct Window {
    pub first_tick: u32,
    pub last_tick: u32,
    pub duration_ms: f32,
    pub min_distance_m: f32,
    pub peak_distance_m: f32,
    pub peak_speed_m_s: f32,
}

/// Both entry thresholds must hold to start. Exceeding either exit threshold
/// ends the window before that sample, even for a single tick at a loop seam.
pub fn detect(
    distance_m: &[f32],
    speed_m_s: &[f32],
    fps: u16,
    limits: &Limits,
) -> Result<Vec<Window>, String> {
    if fps == 0 || distance_m.is_empty() || distance_m.len() != speed_m_s.len() {
        return Err(
            "expected positive fps and equally sized, nonempty distance and speed tracks".into(),
        );
    }
    u32::try_from(distance_m.len() - 1).map_err(|_| "track exceeds u32 tick range")?;
    let valid = |x: f32| x.is_finite() && x >= 0.0;
    if ![
        limits.enter_m,
        limits.exit_m,
        limits.enter_speed_m_s,
        limits.exit_speed_m_s,
    ]
    .into_iter()
    .all(valid)
        || limits.exit_m < limits.enter_m
        || limits.exit_speed_m_s < limits.enter_speed_m_s
    {
        return Err(
            "expected finite nonnegative limits with exit thresholds >= entry thresholds".into(),
        );
    }
    for (tick, (&d, &s)) in distance_m.iter().zip(speed_m_s).enumerate() {
        if !valid(d) || !valid(s) {
            return Err(format!(
                "expected finite nonnegative distance and speed at tick {tick}"
            ));
        }
    }

    let mut windows = Vec::new();
    let mut i = 0;
    while i < distance_m.len() {
        if distance_m[i] > limits.enter_m || speed_m_s[i] > limits.enter_speed_m_s {
            i += 1;
            continue;
        }
        let first = i;
        let mut min_distance_m = distance_m[i];
        let mut peak_distance_m = distance_m[i];
        let mut peak_speed_m_s = speed_m_s[i];
        i += 1;
        while i < distance_m.len()
            && distance_m[i] <= limits.exit_m
            && speed_m_s[i] <= limits.exit_speed_m_s
        {
            min_distance_m = min_distance_m.min(distance_m[i]);
            peak_distance_m = peak_distance_m.max(distance_m[i]);
            peak_speed_m_s = peak_speed_m_s.max(speed_m_s[i]);
            i += 1;
        }
        let last = i - 1;
        let elapsed = (last - first) as u64 * 1000;
        if elapsed >= u64::from(limits.min_ms) * u64::from(fps) {
            windows.push(Window {
                first_tick: first as u32,
                last_tick: last as u32,
                duration_ms: elapsed as f32 / f32::from(fps),
                min_distance_m,
                peak_distance_m,
                peak_speed_m_s,
            });
        }
    }
    Ok(windows)
}

/// Incoming segment speed in m/s. Tick zero uses the first outgoing segment.
/// Each segment contributes separately so reversing direction cannot cancel a spike.
/// A single finite position has zero observed motion.
pub fn speeds(path: &[Vec3], fps: u16) -> Vec<f32> {
    let mut result = Vec::with_capacity(path.len());
    if let Some(first) = path.first() {
        result.push(if first.is_finite() { 0.0 } else { f32::NAN });
        result.extend(
            path.windows(2)
                .map(|p| p[1].distance(p[0]) * f32::from(fps)),
        );
        if result.len() > 1 {
            result[0] = result[1];
        }
    }
    result
}

/// Expand ordered, disjoint, zero-based inclusive annotations to a per-tick mask.
pub fn annotated(frames: usize, intervals: &[[u32; 2]]) -> Result<Vec<bool>, String> {
    if intervals.is_empty() {
        return Err("expected at least one annotated interval".into());
    }
    let mut next = 0;
    for &[first, last] in intervals {
        if (first as usize) < next || first > last || last as usize >= frames {
            return Err(format!(
                "invalid or overlapping interval [{first}, {last}] for {frames} frames"
            ));
        }
        next = last as usize + 1;
    }
    let mut mask = vec![false; frames];
    for &[first, last] in intervals {
        mask[first as usize..=last as usize].fill(true);
    }
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        enter_m: 0.01,
        exit_m: 0.02,
        enter_speed_m_s: 0.1,
        exit_speed_m_s: 0.2,
        min_ms: 0,
    };

    #[test]
    fn elapsed_time_is_rate_independent_and_inclusive() {
        for fps in [30, 60, 120] {
            let samples = vec![0.0; usize::from(fps) / 10 + 1];
            let mut limits = Limits {
                min_ms: 100,
                ..LIMITS
            };
            let windows = detect(&samples, &samples, fps, &limits).unwrap();
            assert_eq!(windows.len(), 1);
            assert_eq!(windows[0].duration_ms, 100.0);
            limits.min_ms += 1;
            assert!(detect(&samples, &samples, fps, &limits).unwrap().is_empty());
        }
    }

    #[test]
    fn hysteresis_resets_on_either_gap_and_never_wraps() {
        let distances = [0.01, 0.02, 0.0, 0.03, 0.02, 0.0, 0.0, 0.0, 0.01];
        let speeds = [0.1, 0.2, 0.0, 0.0, 0.0, 0.0, 0.3, 0.2, 0.1];
        let windows = detect(&distances, &speeds, 60, &LIMITS).unwrap();
        let ticks: Vec<_> = windows
            .iter()
            .map(|w| (w.first_tick, w.last_tick))
            .collect();
        assert_eq!(ticks, [(0, 2), (5, 5), (8, 8)]);
        assert_eq!(windows[0].min_distance_m, 0.0);
        assert_eq!(windows[0].peak_distance_m, 0.02);
        assert_eq!(windows[0].peak_speed_m_s, 0.2);
        assert_eq!(windows[1].duration_ms, 0.0);
    }

    #[test]
    fn fast_reversal_never_looks_stationary() {
        let path = [Vec3::ZERO, Vec3::X, Vec3::ZERO, Vec3::Y * 2.0];
        let speed = speeds(&path, 30);
        assert_eq!(speed, [30.0, 30.0, 30.0, 60.0]);
        assert!(detect(&[0.0; 4], &speed, 30, &LIMITS).unwrap().is_empty());
        assert_eq!(speeds(&path[..1], 30), [0.0]);
        assert!(speeds(&[], 30).is_empty());
    }

    #[test]
    fn rejects_invalid_tracks_and_thresholds() {
        assert!(detect(&[], &[], 60, &LIMITS).is_err());
        assert!(detect(&[0.0], &[], 60, &LIMITS).is_err());
        assert!(detect(&[0.0], &[0.0], 0, &LIMITS).is_err());
        for bad in [f32::NAN, f32::INFINITY, -0.1] {
            assert!(detect(&[bad], &[0.0], 60, &LIMITS).is_err());
            assert!(detect(&[0.0], &[bad], 60, &LIMITS).is_err());
            let limits = Limits {
                enter_m: bad,
                ..LIMITS
            };
            assert!(detect(&[0.0], &[0.0], 60, &limits).is_err());
        }
        for limits in [
            Limits {
                exit_m: 0.0,
                ..LIMITS
            },
            Limits {
                exit_speed_m_s: 0.0,
                ..LIMITS
            },
        ] {
            assert!(detect(&[0.0], &[0.0], 60, &limits).is_err());
        }
    }

    #[test]
    fn annotation_endpoints_are_inclusive_and_unambiguous() {
        assert_eq!(
            annotated(4, &[[0, 0], [2, 3]]).unwrap(),
            [true, false, true, true]
        );
        assert!(annotated(4, &[]).is_err());
        assert!(annotated(4, &[[3, 2]]).is_err());
        assert!(annotated(4, &[[0, 4]]).is_err());
        assert!(annotated(4, &[[1, 1], [1, 1]]).is_err());
        assert!(annotated(4, &[[0, 2], [2, 3]]).is_err());
        assert!(annotated(4, &[[3, 3], [0, 1]]).is_err());
    }
}
