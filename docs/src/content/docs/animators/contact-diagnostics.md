---
title: Compare animation contacts
description: Diagnose individual contact errors and compare two builds across the example packs.
---

## Compare two builds

Build the CLI at both revisions and keep the two binaries in separate locations. Run both against the same packs on the same machine.

```powershell
python tools/dev/contact_matrix.py C:\qa\baseline.exe target\dev-fast\backlot-cli.exe
```

The offline suite checks tonic-care, corridor-qa, custom-body-qa and floss-emote in default, canonical Stage 1 and blend-clearance modes. The 390 cases include known failures. Exit zero means no tracked metric got worse and no case lost coverage. Read the candidate failure count separately. A change in tick count, pair identity or audit budgets requires review. For a new solver, check improvements and tradeoffs per pair before accepting a baseline change.

## Trace one scene

```powershell
backlot-cli audit showcase/phase1-pocs/tonic-care/packs/backlot.poc.tonic-care --matrix fast --stage1-ik --canonical-pelvis --blend-clearance --fps 60 --contact-trace --out-report trace.json
```

Choose 30, 60 or 120 Hz. Per-tick reports can be large. Each pair's `contact_trace.contacts` contains point targets for effective pins and effectors. The observed point uses the rotated local grip offset. The requested gap for a point target is zero. Errors and reach corrections are millimetres. The optional arm solve reports the winning candidate's wrist swing and twist excess in degrees, elbow twist, target and solved point. Reach excess is the amount trimmed by the solver's two-bone reach bounds. An unreachable target can still have a measurable error.

The `offline_fk` source reconstructs the final pose from the animated layers. In `supports`, compare the feet before and after IK alongside the pelvis offset, clip and leg weights. A missing measurement stays absent. The contact trace leaves budgets and solver choices unchanged.

## Inspect stored evidence

```powershell
python tools/dev/inspect_capture.py target\dev-fast\backlot-cli.exe report.json --tick 125
```

This read-only tool runs the existing strict tonic-care v2 evaluator. It shows the worst measured tip error, the selected tick, tick gaps and same-tick solver radial offset. Those two distances use different reference geometry. Earlier recordings only have a combined wrist clamp flag. Missing split angles remain unknown. An incomplete window stays rejected even when the supplied fixed boxes are clear. Only a successful exit with `ok: true` passes strict replay.

## Separate grip drift from target error

Run `python tools/dev/inspect_capture.py <cli> <report.json> --tick <n>` to inspect a stored v2 attempt. The measured grip is the observed hand socket transformed into the prop's local frame. The first valid sample establishes the reference. Following samples report `socket_drift_mm` and `socket_reference_tick`. Missing or invalid inputs and discontinuities break the segment. The reference sample has no drift measurement. A rigidly moving hand and prop can have zero drift while the tip misses its target.

`solver_radial_mm` is a corridor estimate. It can come from authored or hybrid geometry. `arm_solver_residual_mm` measures the distance from the winning IK solution to its own goal when those two points were captured. Older reports lack this information. Neither distance measures how closely the game applied a particular arm command. That comparison requires matching the same contact, tick and actor to an observed endpoint. The original strict evaluator still determines the verdict.
