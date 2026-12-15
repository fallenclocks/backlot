---
title: Compare animation contacts
description: Diagnose individual contact errors and compare two builds across the example packs.
---

## Compare two builds

Use Python 3.11 or newer. Build each revision with `cargo build --profile dev-fast -p backlot-cli`, saving the baseline executable separately before building the candidate. Both builds need the audit flags shown below and must run against the same checkout of the showcase packs. The two-argument command runs 390 cases at 60 Hz.

```powershell
python -B tools/dev/contact_matrix.py C:\qa\baseline.exe target\dev-fast\backlot-cli.exe
```

For a scheduled job or CI step, run this single command from the repository root after building both revisions. Save the JSON alongside the two revision IDs and propagate the command's exit code.

```powershell
python -B tools/dev/contact_matrix.py C:\qa\baseline.exe target\dev-fast\backlot-cli.exe --fps 30 60 120 --out-report .cache\contact-comparison.json
```

This offline-only comparison runs 1,170 cases per build. At each rate, tonic-care (25), corridor-qa (25), custom-body-qa (75 across three scenes) and floss-emote (5 solo) run in three modes. All use `--matrix full`. The default mode uses no extra flags, `stage1` adds `--stage1-ik --canonical-pelvis`, and `preview` also adds `--blend-clearance`. The runner checks the requested rate against keyframe tick and time on each pair. It uses repository clips and needs no game installation, captures or private data. Temporary audit files are discarded.

| Exit | Result | Interpretation |
| --- | --- | --- |
| 0 | `clean` | All cases compared without a tracked regression or coverage change. Existing audit failures can remain. |
| 1 | `changed` | At least one case worsened, newly failed, gained a clearance clamp or a new contact-rule failure, changed duration, or gained or lost clearance measurements. |
| 2 | `invalid` | The comparison could not be verified. Check the error and completed case count. Invalid arguments or report write errors may leave no new file. |

Read `summary.baseline` and `summary.candidate` for passing and failing case counts. A case can count toward both `regression_cases` and `coverage_changes`. Only complete groups contribute to the summary. The report groups cases by pack, rate and mode. Each case identifies the scene and both builds, with separate verdicts, audit issues, tick counts, measurements and reasons for review.

Group metrics show the worst maximum, lowest clearance or summed counts. Each delta is candidate minus baseline. The `measured` array counts baseline and candidate observations in that order. A missing clearance stays `null`. Review cases individually since a group improvement can hide a worse pair. Compare each case at the same rate before accepting a baseline change. Run `python -B tools/dev/test_contact_matrix.py` for synthetic checks without either executable.

## Trace one scene

```powershell
backlot-cli audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --matrix fast --stage1-ik --canonical-pelvis --blend-clearance --fps 60 --contact-trace --out-report trace.json
```

Choose 30, 60 or 120 Hz. Per-tick reports can be large. Each pair's `contact_trace.contacts` contains point targets for effective pins and effectors. The observed point uses the rotated local grip offset. The requested gap for a point target is zero. Errors and reach corrections are millimetres. The optional arm solve reports the winning candidate's wrist swing and twist excess in degrees, elbow twist, target and solved point. Reach excess is the amount trimmed by the solver's two-bone reach bounds. An unreachable target can still have a measurable error.

The `offline_fk` source reconstructs the final pose from the animated layers. In `supports`, compare the feet before and after IK alongside the pelvis offset, clip and leg weights. A missing measurement stays absent. The contact trace leaves budgets and solver choices unchanged.

## Trace shared-origin entry

Use `--contact-trace --out-report trace.json` on a `shared_origin` scene. For each pair, group `contact_trace.entry_stages` by `tick` and `role`. Follow `sampled`, `inertialized`, `guard` (head approach), `floor`, `blend`, `torso_guard`, `paired` and `final` in order. The final pose includes Stage 1 when enabled. Intermediate stages require both shared clip layers on the same tick.

Each `gaps_mm` matrix has four rows in left forearm, left hand, right forearm, right hand order. Columns correspond to the partner's pelvis, belly and chest. Negative gaps mean overlap. Compare `radii_mm` in row order and `torso_radii_mm` in column order to distinguish changing proxy dimensions from changing motion.

For an offline-only comparison, repeat the command with one `--entry-ablation` option.

| Value | Change |
| --- | --- |
| `off` | Skip entry inertialization and its guards. |
| `advance` | Advance the clip clock during alignment. |
| `uniform` | Use the ordinary half-life for the upper body. |

The JSON report records the requested `entry_ablation` at the top level and on each scene where it applied. Other scenes emit a warning and omit the scene field. Diagnostic runs always return a nonzero exit code and mark every pair, scene and report as non-passing. Compare measured gaps and issues, then remove the flag for a normal audit.

## Inspect stored evidence

```powershell
python tools/dev/inspect_capture.py target\dev-fast\backlot-cli.exe report.json --tick 125
```

This read-only tool runs the existing strict tonic-care v2 evaluator. It shows the worst measured tip error, the selected tick, tick gaps and same-tick solver radial offset. Those two distances use different reference geometry. Earlier recordings only have a combined wrist clamp flag. Missing split angles remain unknown. An incomplete window stays rejected even when the supplied fixed boxes are clear. Only a successful exit with `ok: true` passes strict replay.

## Separate grip drift from target error

Run `python tools/dev/inspect_capture.py <cli> <report.json> --tick <n>` to inspect a stored v2 attempt. The measured grip is the observed hand socket transformed into the prop's local frame. The first valid sample establishes the reference. Following samples report `socket_drift_mm` and `socket_reference_tick`. Missing or invalid inputs and discontinuities break the segment. The reference sample has no drift measurement. A rigidly moving hand and prop can have zero drift while the tip misses its target.

`solver_radial_mm` is a corridor estimate. It can come from authored or hybrid geometry. `arm_solver_residual_mm` measures the distance from the winning IK solution to its own goal when those two points were captured. Older reports lack this information. Neither distance measures how closely the game applied a particular arm command. That comparison requires matching the same contact, tick and actor to an observed endpoint. The original strict evaluator still determines the verdict.
