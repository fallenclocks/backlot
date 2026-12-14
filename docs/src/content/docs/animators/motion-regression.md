---
title: Check synchronized motion takes
description: Compare positional BCLP playback with reference joint centers across every frame and actor pair.
---

Use `tools/dev/check_motion_set.py` to check the geometry of a batch of imported takes.
This is an **offline-only** test of the decoded positional tracks. It does not exercise
runtime retargeting, IK, surface contact, interpolation between samples or in-game playback.

## Prepare a suite

Keep a trusted copy of each role's `centers.npz` from source sampling. Point the
suite at candidate `motion.bclip` files and those fixed references. Regenerating
both inputs together can hide changes to the source mapping. Use a shared coordinate
frame and start time for all actors. A role's location relative to the other actors
is part of the test.

Save the following as `.cache/motion/suite.json` and set the frame count and sample
rate to the values for your take. Add one entry to `takes` per animation. Paths
are absolute or relative to the manifest directory.

```json
{
  "takes": [
    {
      "name": "turn",
      "fps": 30,
      "frames": 61,
      "roles": [
        {"name": "lead", "clip": "lead/motion.bclip", "centers": "lead/centers.npz"},
        {"name": "follow", "clip": "follow/motion.bclip", "centers": "follow/centers.npz"}
      ]
    }
  ]
}
```

Give each take a unique name and at least two distinctly named roles. Each role
within a take needs its own clip and reference paths. Identical motion at different
paths can share a clip ID. The manifest defines which roles and takes are expected.
Check the reported coverage against your source inventory, as an omitted take or
a swap of both the clip and its reference cannot be inferred from geometry.

## Run and read the check

Use Python with NumPy and SciPy installed. From the repository root, run

```powershell
python -B tools/dev/check_motion_set.py .cache/motion/suite.json --joint-mm 3 --relative-mm 5 --out .cache/motion/check.json
```

The command prints JSON. The optional `--out` writes a second copy. The defaults
allow a maximum of **3 mm** per joint and **5 mm** per relative vector. These are
regression budgets for accumulated quantization error. Set either limit explicitly
in millimeters to change it. A single sample above either limit fails its take.

| Exit | Meaning |
| --- | --- |
| 0 | Every listed take passed both limits. |
| 1 | Geometry exceeded a limit. All takes were measured. |
| 2 | Invalid input, clock mismatch, or file error. Fix the reported error before interpreting coverage. |

Look at `worst_joint` and `worst_relative` for the take, zero-based tick, role names,
corresponding bone names and `error_mm`. Divide the tick by the take's `fps` to find
the sample time in seconds. The checker measures the Euclidean error of each joint
and the vector from one joint to another across roles, preserving direction.
An error shared by both actors can leave their spacing unchanged, while opposing
errors can make the spacing fail even when each joint passes.

`coverage.ticks` counts each take's frames once. `role_ticks` counts them once per
actor. Every unordered role pair contributes every joint combination per tick.
For the example with 20 reference joints on each actor, expect 61 ticks, 122 role
ticks, 2,440 joint samples and 24,400 relative samples.

## Input contract

- Use unflagged, marker-free BCLP v1 positional clips with a nonempty clip ID,
  950 mm source pelvis height and 21 distinct translation and rotation tracks.
  Each role must match the declared integer `fps` (1–240), `frames` (1–18,000)
  and duration `round(1000 * (frames - 1) / fps)` in milliseconds.
- The checker verifies the clip checksum, decodes half-millimeter translations and
  normalized XYZW rotations, adds 0.95 m to the pelvis Z translation, then composes
  parent transforms from the pelvis outward. It does not fit or align the actors.
- Each NPZ key is a decimal Backlot bone ID. Each array contains finite floating-point
  XYZ centers in meters with shape `(frames, 3)`, using the same 0.95 m vertical
  origin. Supply all canonical biped joints except `SKEL_ROOT` and synthetic
  `SKEL_Spine2`. If the source has a measured `SKEL_Spine2`, include key `24817`
  for a 21st joint. The intermediate transform participates in the spine chain
  in either case.

Run `python -B tools/dev/test_check_motion_set.py` for synthetic tests without
any motion assets. Keep local inputs and reports out of version control.
