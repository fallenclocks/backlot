//! Parity of the two soft-stretch IK reach functions.
//!
//! `backlot_stage::soft_stretch_ik_reach` is what the stage plans a two-bone solve with;
//! `backlot_native::cr_skeleton::soft_stretch_ik_reach` is what the skeleton hook applies. They
//! are meant to be the same maths, but `backlot-stage` and `backlot-native` may not depend on
//! each other, so each carries its own copy. This crate depends on both, so it is where a drift
//! between the copies gets caught.

use backlot_native::cr_skeleton::soft_stretch_ik_reach as native_reach;
use backlot_stage::soft_stretch_ik_reach as stage_reach;

const TOLERANCE: f32 = 1e-5;

/// Bone lengths in metres: real limb segments, strongly unequal pairs, and degenerate values.
const BONE_LENGTHS: [f32; 16] = [
    0.0, 1e-6, 1e-4, 0.01, 0.05, 0.12, 0.24, 0.31, 0.38, 0.45, 0.52, 0.75, 1.0, 2.5, 10.0, 1.0e4,
];

/// Target distances as a fraction of `upper + lower`, dense around the two breakpoints of the
/// curve (`0.94` where the soft zone starts and `0.992` where it saturates).
const REACH_FRACTIONS: [f32; 31] = [
    -1.0, 0.0, 1e-6, 0.01, 0.02, 0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 0.93, 0.9399, 0.94, 0.9401,
    0.945, 0.95, 0.96, 0.97, 0.98, 0.99, 0.9919, 0.992, 0.9921, 1.0, 1.01, 1.1, 1.5, 2.0, 10.0,
    1.0e4,
];

/// Absolute target distances, for the floor of the curve (`min_reach` is 2 cm or `|l1 - l2|`).
const ABSOLUTE_DISTANCES: [f32; 9] = [-0.5, 0.0, 1e-5, 0.0199, 0.02, 0.0201, 0.05, 0.3, 3.0];

fn assert_parity(raw_dist: f32, upper: f32, lower: f32) {
    let (stage, stage_clamped) = stage_reach(raw_dist, upper, lower);
    let native = native_reach(raw_dist, upper, lower);
    assert!(
        stage.is_finite() && native.is_finite(),
        "non-finite reach for finite input: raw={raw_dist} upper={upper} lower={lower} \
         stage={stage} native={native}"
    );
    assert!(
        (stage - native).abs() <= TOLERANCE,
        "stage and native soft-stretch reach disagree: raw={raw_dist} upper={upper} \
         lower={lower} stage={stage} native={native}"
    );
    // The stage's `clamped` flag says which side of the curve was taken: the soft zone only
    // ever shortens the reach, everything below it never does.
    if stage_clamped {
        assert!(
            native <= raw_dist + TOLERANCE,
            "soft zone lengthened the reach: raw={raw_dist} upper={upper} lower={lower} \
             native={native}"
        );
    } else {
        assert!(
            native >= raw_dist - TOLERANCE,
            "linear zone shortened the reach: raw={raw_dist} upper={upper} lower={lower} \
             native={native}"
        );
    }
}

#[test]
fn stage_and_native_soft_stretch_reach_agree_over_a_grid() {
    let mut samples = 0usize;
    for upper in BONE_LENGTHS {
        for lower in BONE_LENGTHS {
            let total = upper + lower;
            for fraction in REACH_FRACTIONS {
                assert_parity(total * fraction, upper, lower);
                samples += 1;
            }
            for raw_dist in ABSOLUTE_DISTANCES {
                assert_parity(raw_dist, upper, lower);
                samples += 1;
            }
        }
    }
    assert_eq!(
        samples,
        BONE_LENGTHS.len() * BONE_LENGTHS.len() * (REACH_FRACTIONS.len() + ABSOLUTE_DISTANCES.len())
    );
}

#[test]
fn stage_and_native_soft_stretch_reach_agree_on_a_fine_sweep_of_a_real_limb() {
    // Thigh and calf of the average preset, swept in 0.1 mm steps from zero to 1.2x full length.
    let (upper, lower) = (0.45_f32, 0.43_f32);
    let total = upper + lower;
    let steps = (total * 1.2 / 0.0001) as u32;
    for i in 0..=steps {
        assert_parity(i as f32 * 0.0001, upper, lower);
    }
}

#[test]
fn stage_and_native_soft_stretch_reach_treat_non_finite_input_alike() {
    let specials = [f32::NAN, f32::INFINITY, f32::NEG_INFINITY];
    let ordinary = [0.0_f32, 0.3, 0.45, 2.0];
    let mut cases = Vec::new();
    for s in specials {
        for a in ordinary {
            for b in ordinary {
                cases.push((s, a, b));
                cases.push((a, s, b));
                cases.push((a, b, s));
            }
        }
    }
    for (raw_dist, upper, lower) in cases {
        let (stage, _) = stage_reach(raw_dist, upper, lower);
        let native = native_reach(raw_dist, upper, lower);
        assert!(
            (stage.is_nan() && native.is_nan()) || stage == native,
            "raw={raw_dist} upper={upper} lower={lower} stage={stage} native={native}"
        );
    }
}
