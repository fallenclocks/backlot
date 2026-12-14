---
title: Find contact and support windows
description: Inspect paired joint motion, possible support, and sliding in synchronized BCLP takes.
---

`backlot-cli motion-events` is **offline-only**. It reports when joint centers stay close and when a joint remains near a horizontal support. It leaves the animation, root settings and IK budgets unchanged.

## Inspect a take

Use an [alignment manifest](/animators/support-alignment/) directly, or provide just one actor and omit `contacts` to inspect support. Paths are relative to the manifest. Use synchronous absolute BCLP tracks in one shared Z-up frame, with root motion already baked into the pelvis. Each role needs a name, a scale and a root support policy. Detection uses the original geometry before applying scale or solving IK.

```json
{
  "actors": [
    {
      "clip": "lead.bclip",
      "settings": {"role": "lead", "scale": 1, "support": "fixed"}
    },
    {
      "clip": "follow.bclip",
      "settings": {"role": "follow", "scale": 1.1, "support": "floor", "max_root_m": 0.06, "max_hand_m": 0.15}
    }
  ],
  "contacts": [
    {
      "a": {"role": "lead", "bone": "SKEL_L_Hand"},
      "b": {"role": "follow", "bone": "SKEL_R_Hand"},
      "weight": 1
    }
  ],
  "events": {
    "planes": [
      {"role": "lead", "bone": "SKEL_Pelvis", "height_m": 0.58}
    ],
    "proximity": {
      "enter_m": 0.15, "exit_m": 0.18,
      "enter_speed_m_s": 0.25, "exit_speed_m_s": 0.4, "min_ms": 100
    }
  }
}
```

```powershell
backlot-cli motion-events take.json --format json
```

The optional `events` block belongs to this command only. Omit it when passing the manifest to `align-motion`. The report contains the effective settings, clip IDs, observed timing and support tracks. Invalid, missing or mismatched input returns 2. Successful analysis returns 0 even if no candidates were found.

The command accepts baked motion and all-zero root tracks. It rejects nonzero root deltas and additive layers. T-pose tracks use the same arm conversion as the offline audit. A wrap loop keeps its unique keys. Nonlooping clips whose duration is a full frame count divided by the frame rate are sampled through the endpoint, adding one sample. The JSON `sampling` array records these adaptations in actor order. Use the resulting tick indices for annotations.

## Interpret the evidence

Detection starts when both distance and speed are at or below the entry limits. It ends before the first tick that exceeds either exit limit. The clock uses inclusive, zero-based tick indices. Minimum duration measures elapsed time, so a 100 ms window needs four samples at 30 Hz. Each speed uses the incoming segment, with the first outgoing segment reused at tick zero. The last tick never wraps to the first.

| Test | Entry distance | Exit distance | Entry speed | Exit speed | Minimum time |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pair proximity | 150 mm | 180 mm | 0.25 m/s | 0.40 m/s | 100 ms |
| Support height | 25 mm | 45 mm | 0.08 m/s | 0.14 m/s | 100 ms |

These defaults are screening heuristics. Replace the complete `events.proximity` or `events.support` object to test other limits.

- **Pair timing** uses the length and speed of the relative vector. Two joints moving together can remain in contact. Fast crossings can be excluded even when the distance is small. Proximity cannot establish intent, skin clearance or pressure.
- **Annotations** can supply known timing. Set `events.intervals` to one entry per input pair in the same order. For two pairs, `[[[3, 8], [12, 18]], null]` supplies two inclusive windows for the first and uses detection for the second. Ranges must be nonempty, ordered, disjoint and within the clip. The report retains the inferred windows independently under `detected`.
- **Known supports** take a joint-center height in meters. Include any sole, prop or seat offset. Horizontal motion contributes to speed. A window whose horizontal excursion from its first sample exceeds `events.max_slide_m` (default 0.03 m) is flagged as sliding.
- **Estimated supports** use the lower fifth percentile of available foot heights pooled per actor. A stationary lifted actor can still produce low-band candidates. Inspect `estimated_height` and `missing_feet` before using the results. A seat requires an explicit pelvis height. No detected support automatically pins or lifts an actor.
- **Canonical proxies** use the average skeleton wherever position channels are absent. Use them to screen rotation-only takes. They do not measure original body dimensions or establish source contact. Scene placement, support surfaces and the semantics of each declared pair must be verified separately.

## Diagnose reachability

Add `--reach` to compute limb slack and, when contacts are present, compare the alignment plan with independent geometric lower bounds. The command uses the same configured pivots and scale as `align-motion`. It never infers new movement budgets from the support candidates. Contact windows select a second set of measurements from the same plan, so annotations cannot improve the full-take verdict.

```powershell
backlot-cli motion-events take.json --reach --format json
backlot-cli motion-events take.json --reach --max-error-mm 5 --format json
```

For one actor, inspect the least extension and flexion slack and the associated ticks for each tracked arm and leg. These are distances to the outer and inner radii of the two-segment chain. Straight limbs can have zero extension slack. Missing chains are listed separately. A single actor has no pair verdict.

In human output, `backlot-cli motion-events take.json --reach` names the worst failing full-take contact, tick, measured error and excess over the limit. A movement or arm constraint is named only when its geometric lower bound proves a miss. The bound cannot tell you how far to move a particular actor. Unresolved misses need inspection of the shared plan. Source key checks remain separate.

With contacts, `reach.pairs` follows input order. Each `full` and `active` summary counts each sample once, identifies the peak residual and records its lower bounds. No timing evidence produces a null active result. Check `active_pairs` for coverage. An active verdict describes only pairs with covered ticks.

1. A residual within the limit counts toward `within_limit`.
2. A `budget_misses` sample exceeds the limit even if both roots and wrists can spend their entire permitted displacements on this pair. Floor roots can only translate horizontally. Free roots can also adjust vertically.
3. An `arm_reach_misses` sample clears the budget test but exceeds the limit when accounting for the distance between a shoulder and the wrist. The bound uses segment lengths, including the minimum distance when folded. It checks both arms together and each arm against the other endpoint's movement cap.
4. Other misses remain in `unresolved_misses`. A low bound cannot prove that a feasible shared pose exists. One root offset must work for the whole take and different contacts can compete for one arm. Inspect `limited_roots` and `rejected_hands` for evidence of these constraints.

Also check `shared_root`. Two ticks can each be reachable independently yet require incompatible root placements. Subtracting their drift vectors cancels the constant root translation. After allowing both samples to spend their full joint budgets, half the remaining distance is a lower bound on the peak error. The report gives the two witness ticks and the bound. It checks six coordinate extrema per pair and per window selection. An absent witness does not establish feasibility. This is a separate test of the peak, so it does not change individual sample counts.

The per-sample bound calculations allow more freedom than the planner. They ignore collisions, surface shapes, joint-angle limits and temporal coupling. A rounding guard of 0.01 mm or eight times float32 machine epsilon times the magnitude, whichever is larger, applies only to attributing misses and checking consistency. The pass threshold is exact.

Without `--max-error-mm` the diagnostic uses 5 mm for reporting and returns 0 on successful analysis. An explicit nonnegative finite limit requires `--reach` and at least one contact. It returns 1 if the full-take peak exceeds that limit, even if all active intervals pass. For full-period nonlooping clips the CLI independently evaluates all original keys as well, so interpolation cannot hide a peak. The optional `source_keys` summary uses original indices. The `gate_passed` field combines both checks, while `reach.full_passed` describes the sampled grid alone. Invalid or contradictory evidence returns 2.
