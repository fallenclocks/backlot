# Issue #42 · Calibrated tonic-care recheck · 2026-12-13

**wired-but-unverified.** Strict replay passed 0/7 windows in one retail RDR2 Story Mode scene on Windows, build 1.0.1491.50. The single-player gate confirmed and live smoke passed 5/5. [Numeric results and report hashes](summary.json) cover all runs, including failures. Raw reports and game images stay local.

## Setup

The dev-fast core stayed at `25c96c6` throughout. Runs 01–04 used its CLI. Runs 05–07 used the CLI changes in `dcc0928` to batch reads of the bounded history. No game reload, pack edits or threshold changes occurred between groups. The same-session `p_bottlemedicine01x` export yielded a 216.901 mm axis along local Z, offset 1.051 mm on Y. The capsule used the larger transverse half-extent, 33.704 mm.

The declared test set contained one stationary, unattached `p_crate01x`. Its identity and transform matched before and during capture. The general survey returned four invalid handles. Coverage of other objects is unknown. The ground reading measures support at the rig probe, with no claim about intervening surfaces.

## Observations

| Run | Samples / requested | Missing sequences | Solver wrist clamps | Mean / max tip error (mm) |
| --- | ---: | --- | ---: | ---: |
| 01 | 418 / 420 | 177, 273 | 109 | 7.85 / 15.21 |
| 02 | 319 / 320 | 9 | 19 | 8.06 / 15.27 |
| 03 | 149 / 150 | 107 | 0 | 7.46 / 14.74 |
| 04 | 120 / 120 | None | 20 | 8.15 / 13.53 |
| 05 | 420 / 420 | None | 229 | 7.72 / 14.52 |
| 06 | 320 / 320 | None | 79 | 21.93 / 80.00 |
| 07 | 150 / 150 | None | 12 | 7.91 / 13.82 |

Every window began at sequence 1. All 1,896 recorded samples had matching pose, scan, rig and solver ticks, including terrain readings. The last three windows had 890/890 samples with zero gaps, failures or stale reads. Batching reduces contention but cannot guarantee a publication on a busy tick.

The collector and independent strict replay both returned exit 1 and `ok: false` for each file. Runs 01–03 failed continuity. Runs 04–07 failed the requirement for axial depth below −5 mm at both ends. All seven sampled sustained contact. Stopping the scene detaches the prop and cannot prove a measured withdrawal. These error statistics describe captured rows only.

During ticks 20596–20667, measured tip error exceeded 20 mm for 72 consecutive samples. At tick 20649 the measured error reached 80.004 mm while solver radial offset was about 6.1 mm. Grip error stayed below 2.35 mm in that window. Compare the applied bottle axis and measured lip midpoint with the requested target through this interval before adjusting the hand solve.

Separate local hand samples from two views reached the 155° twist limit on 0/96 reads. A further 2/68 diagnostic reads reached it within 0.001°. These asynchronous observations cannot explain all 320/890 solver clamp flags in runs 05–07. Record the winning candidate's twist and swing excess separately on the same tick next time.

## Controls and teardown

The isolated fixed-box replay accepted runs 04–07 and rejected the three gapped runs. Copies of run 07 failed for an injected overlap, removed sample and stale scan at indices 0, 75 and 74 respectively. The full strict command rejected all three copies at the existing endpoint error first.

Cancellation stopped at sequence 16 with no later writes. Trace tick 23674 recorded prop detach and AI release. The prop was gone, both test cameras were gone and zero active scenes, leases or corridors remained. The game exited normally. All nine temporary files matched their installation hashes before removal and the original Backlot settings were restored. Layer and collision restoration, additional terrain, wall and blocked approaches, and the 30 fps / high frame rate comparison remain unverified.
